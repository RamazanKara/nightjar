"""Small file and preview fixtures. The PR job renders real pages in nightjar-desktop-ui."""
import hashlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from PIL import Image

if __package__:
    from . import plugin
else:
    import plugin


class PluginFiles(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name) / "showcase"
        self.folder.mkdir()
        self.recipe = self.folder / "plugin.json"
        self.recipe.write_bytes((plugin.PLUGINS / "showcase/plugin.json").read_bytes())

    def test_strict_files_before_cargo(self):
        with patch.object(plugin, 'cargo') as cargo:
            for name in ('showcase', 'ledger', 'almanac', 'pebble', 'high-score'):
                plugin.recipe(plugin.PLUGINS / name)
            self.assertEqual(cargo.call_count, 5)
            data = json.loads(self.recipe.read_bytes())
            data['script'] = 'custom'
            self.recipe.write_text(json.dumps(data))
            with self.assertRaises(ValueError):
                plugin.recipe(self.folder)
            self.recipe.write_bytes(b' ' * 16385)
            with self.assertRaises(ValueError):
                plugin.recipe(self.folder)
            self.assertEqual(cargo.call_count, 5)

    def test_one_folder_when_main_moves(self):
        # A GitHub pull_request checkout is a merge commit. Its first parent can be
        # newer than the event's base SHA. Only the contributor's change belongs to it.
        root = self.folder.parent
        target = root / 'client/plugins/sample'
        target.mkdir(parents=True)
        def git(*args):
            return subprocess.check_output(['git', '-c', 'user.name=Test', '-c',
                'user.email=test@example.invalid', '-c', 'commit.gpgSign=false', *args],
                cwd=root, text=True).strip()

        git('init', '-q')
        def commit(*parents):
            git('add', 'client')
            tree = git('write-tree')
            return git('commit-tree', tree, '-m', 'fixture', *[a for p in parents for a in ('-p', p)])

        git('commit', '--allow-empty', '-q', '-m', 'base')
        base = git('rev-parse', 'HEAD')
        recipe = target / 'plugin.json'
        recipe.write_text('v1')
        proposal = commit(base)
        recipe.unlink()
        (root / 'client/main.txt').write_text('upstream')
        advanced = commit(base)
        recipe.write_text('v1')
        merge = commit(advanced, proposal)
        git('update-ref', 'HEAD', merge)
        with patch.object(plugin, 'ROOT', root), patch.object(plugin, 'PLUGINS', target.parent):
            with self.assertRaisesRegex(ValueError, 'one plugin folder'):
                plugin.submission_folder(base)
            self.assertEqual(plugin.submission_folder('HEAD^1'), 'sample')
            recipe.write_text('v2')
            update = commit(merge)
            git('update-ref', 'HEAD', update)
            self.assertEqual(plugin.submission_folder('HEAD^1'), 'sample')
            for path in ('client/other.txt', 'client/plugins/another/plugin.json'):
                other = root / path
                other.parent.mkdir(parents=True, exist_ok=True)
                other.write_text('unrelated')
                git('update-ref', 'HEAD', commit(merge))
                with self.assertRaisesRegex(ValueError, 'one plugin'):
                    plugin.submission_folder('HEAD^1')
                other.unlink()

    def test_errors_identify_the_field(self):
        raw = self.recipe.read_bytes()
        for field, mutator in [
            ('palettes[1].id', lambda d: d['palettes'][1].update(id='ruby')),
            ('texts.de.palettes.missing', lambda d: d['texts']['de']['palettes'].update(missing='Rot')),
            ('$.author', lambda d: d.update(author='www.site.test')),
            ('$.shape.control', lambda d: d['shape'].update(control=27)),
            ('needs', lambda d: d.update(needs=2)),
        ]:
            data = json.loads(raw)
            mutator(data)
            self.recipe.write_text(json.dumps(data, ensure_ascii=False), encoding='utf-8')
            with self.assertRaises(ValueError) as error:
                plugin.recipe(self.folder)
            self.assertIn(field, str(error.exception))

    def test_generated_pictures_fit_the_bundled_budget(self):
        image = self.folder / 'example.png'
        Image.linear_gradient('L').resize((1600, 900)).save(image)
        encoded = plugin.webp(image)
        self.assertLessEqual(len(encoded), plugin.TARGET_SHOT)
        with Image.open(io.BytesIO(encoded)) as preview:
            self.assertEqual(preview.size, (640, 360))
        self.assertLessEqual(6 * len(plugin.PREVIEWS) * plugin.TARGET_SHOT, 1_500_000)

    def test_previews_and_hash(self):
        def fixture(*args, **kwargs):
            if 'env' not in kwargs:
                return
            out = Path(kwargs['env']['NIGHTJAR_SHOTS'])
            for form, mode, page in plugin.PREVIEWS:
                for lang in ('en', 'de', 'ja'):
                    Image.new('RGB', (32, 24), '#CE1E49').save(out / f'{form}-{mode}-{lang}-{page}.png')
        with patch.object(plugin, 'cargo', fixture):
            artifacts = self.folder.parent / 'artifacts'
            with self.assertRaisesRegex(ValueError, 'Missing shots'):
                plugin.check(self.folder, False, artifacts)
            self.assertEqual(len(list((artifacts / 'showcase/shots').iterdir())), 17)
            plugin.check(self.folder, True, None)
            plugin.check(self.folder, False, None)
            # Preserve the stamp and names, replace a valid picture with unrelated art.
            path = self.folder / 'shots/tv-day-home.webp'
            Image.new('RGB', (32, 24), '#0011ff').save(path)
            with self.assertRaisesRegex(ValueError, 'tv-day-home.webp'):
                plugin.check(self.folder, False, artifacts)
            self.assertEqual(len(list((artifacts / 'showcase/fresh').glob('*.png'))), 48)
            self.assertEqual(len(list((artifacts / 'showcase/submitted').glob('*.webp'))), 16)
        stamp = hashlib.sha256(self.recipe.read_bytes()).hexdigest()
        with self.assertRaisesRegex(ValueError, 'Stale'):
            plugin.packaged(self.folder, 'old')
        path = self.folder / 'shots/tv-day-home.webp'
        path.write_bytes(b'x' * (plugin.MAX_SHOT + 1))
        with self.assertRaisesRegex(ValueError, '40 KB'):
            plugin.packaged(self.folder, stamp)
        path.unlink()
        with self.assertRaisesRegex(ValueError, 'Missing'):
            plugin.packaged(self.folder, stamp)


if __name__ == '__main__':
    unittest.main()
