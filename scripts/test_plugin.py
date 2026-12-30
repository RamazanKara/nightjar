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
        # No submitted file is read by this suite, even for an update to a built-in look.
        night = dict.fromkeys(("canvas", "surface", "selected", "control"), "#121212")
        night.update(text="#FFFFFF", quiet="#CCCCCC", accent="#FFDD55")
        self.recipe.write_text(json.dumps({
            "format": 1, "id": "showcase", "version": 1, "name": "Example", "author": "Test",
            "license": "CC0-1.0", "summary": "A test.", "description": "A test plugin.",
            "shape": {"control": 6}, "texts": {"de": {"palettes": {"ruby": "Rot"}}},
            "palettes": [{"id": name, "name": name, "night": night} for name in ("ruby", "lime")],
        }, indent=2), encoding="utf-8", newline="\n")

    def test_strict_files_before_cargo(self):
        with patch.object(plugin, 'cargo') as cargo:
            plugin.recipe(self.folder)
            cargo.assert_called_once()
            data = json.loads(self.recipe.read_bytes())
            data['script'] = 'custom'
            self.recipe.write_text(json.dumps(data))
            with self.assertRaises(ValueError):
                plugin.recipe(self.folder)
            self.recipe.write_bytes(b' ' * 16385)
            with self.assertRaises(ValueError):
                plugin.recipe(self.folder)
            cargo.assert_called_once()

    def test_one_recipe_when_main_moves(self):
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
        recipe.write_text('{"version": 1}')
        proposal = commit(base)
        recipe.unlink()
        (root / 'client/main.txt').write_text('upstream')
        advanced = commit(base)
        recipe.write_text('{"version": 1}')
        merge = commit(advanced, proposal)
        git('update-ref', 'HEAD', merge)
        with patch.object(plugin, 'ROOT', root):
            with self.assertRaisesRegex(ValueError, 'one plugin'):
                plugin.submission(base)
            self.assertEqual(plugin.submission('HEAD^1'), ('sample', 0))
            recipe.write_text('{"version": 2}')
            update = commit(merge)
            git('update-ref', 'HEAD', update)
            self.assertEqual(plugin.submission('HEAD^1'), ('sample', 1))
            for path in ('client/other.txt', 'client/plugins/another/plugin.json',
                         'client/plugins/sample/shots/tv-day-home.webp'):
                other = root / path
                other.parent.mkdir(parents=True, exist_ok=True)
                other.write_text('unrelated')
                git('update-ref', 'HEAD', commit(merge))
                with self.assertRaisesRegex(ValueError, 'one plugin'):
                    plugin.submission('HEAD^1')
                other.unlink()
            recipe.unlink()
            git('update-ref', 'HEAD', commit(merge))
            with self.assertRaisesRegex(ValueError, 'Keep the original'):
                plugin.submission('HEAD^1')
            recipe.write_text('{"version": 1}')
            other.write_bytes(b'picture only')
            git('update-ref', 'HEAD', commit(merge))
            with self.assertRaisesRegex(ValueError, 'Nightjar makes the pictures'):
                plugin.submission('HEAD^1')

    def test_update_must_raise_version(self):
        with patch.object(plugin, 'cargo') as cargo:
            for previous in (1, 2):
                with self.assertRaisesRegex(ValueError, 'version: increase'):
                    plugin.recipe(self.folder, previous)
            cargo.assert_not_called()
            self.recipe.write_text(json.dumps(dict(json.loads(self.recipe.read_bytes()), version=2)))
            plugin.recipe(self.folder, 1)
            cargo.assert_called_once()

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
        max_bytes = len(plugin.PREVIEWS) * plugin.TARGET_SHOT + 65
        self.assertLessEqual(max_bytes, 245_000)
        self.assertLessEqual(6 * max_bytes, 1_500_000)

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
            plugin.check(self.folder, False, artifacts)
            self.assertEqual(len(list((artifacts / 'showcase').glob('*.png'))), 48)
            self.assertFalse((self.folder / 'shots').exists())
            stamp = hashlib.sha256(self.recipe.read_bytes()).hexdigest()
            self.recipe.write_bytes(self.recipe.read_bytes().replace(b'\n', b'\r\n'))
            plugin.check(self.folder, True, None)
            shots = self.folder / 'shots'
            self.assertEqual(len(list(shots.glob('*.webp'))), 16)
            self.assertEqual((shots / plugin.STAMP).read_bytes(), (stamp + '\n').encode())
            # An updated recipe checks successfully over existing maintainer previews.
            self.recipe.write_bytes(self.recipe.read_bytes().replace(b'Example', b'Example Two'))
            plugin.check(self.folder, False, None)
            self.assertEqual((shots / plugin.STAMP).read_bytes(), (stamp + '\n').encode())


if __name__ == '__main__':
    unittest.main()
