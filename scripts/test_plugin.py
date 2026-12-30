"""Small file and preview fixtures. The PR job renders real pages in nightjar-desktop-ui."""
import hashlib
import json
from pathlib import Path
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

    def test_submission_is_one_new_folder(self):
        new = b'client/plugins/sample/plugin.json\0'
        with patch.object(plugin.subprocess, 'check_output', side_effect=[new, b'']):
            self.assertEqual(plugin.added_folder('base'), 'sample')
        for change in (b'client/plugins/second/plugin.json\0', b'client/scripts/plugin.py\0'):
            with patch.object(plugin.subprocess, 'check_output', return_value=new + change):
                with self.assertRaises(ValueError):
                    plugin.added_folder('base')
        with patch.object(plugin.subprocess, 'check_output', side_effect=[new, b'exists']):
            with self.assertRaisesRegex(ValueError, 'new folder'):
                plugin.added_folder('base')

    def test_previews_and_hash(self):
        def fixture(*args, **kwargs):
            if 'env' not in kwargs:
                return
            out = Path(kwargs['env']['NIGHTJAR_SHOTS'])
            for form, mode, page in plugin.PREVIEWS:
                for lang in ('en', 'de', 'ja'):
                    Image.new('RGB', (32, 24), '#CE1E49').save(out / f'{form}-{mode}-{lang}-{page}.png')
        with patch.object(plugin, 'cargo', fixture):
            plugin.check(self.folder, True, None)
            plugin.check(self.folder, False, None)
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
