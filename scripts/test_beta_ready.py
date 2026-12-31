import contextlib, io, pathlib, runpy, sys, unittest
from unittest.mock import patch

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import beta_ready, signing_logins

TAG, COMMIT = 'v9.8.2-beta.3', 'c' * 40


class Ready(unittest.TestCase):
    def ask(self, *full, at=(COMMIT,), tag=TAG):
        def api(path, pick, *more):
            if path == f'RamazanKara/nightjar/git/matching-refs/tags/{tag}':
                self.assertIn(f'select(.ref == "refs/tags/{tag}")', pick)
                return list(at)
            self.assertEqual((path, more), ('RamazanKara/nightjar/releases', ('--paginate',)))
            self.assertIn('select((.draft or .prerelease) | not)', pick)
            return list(full)
        with patch.object(beta_ready, 'api', api):
            return beta_ready.refusal(tag, COMMIT)

    def test_only_while_its_tag_is_there_and_no_full_release_is_as_new(self):
        self.assertIsNone(self.ask('v9.8.0'))
        # A quick 9.8.1 in between, and names that are no version.
        self.assertIsNone(self.ask('v9.8.1', 'v9.8.0', 'nightly', 'v3.0.0-beta.1'))
        self.assertIn('is gone, not at', self.ask(at=()))
        # The next day's beta got the number of the one that failed.
        self.assertIn(f'is at {"d" * 40}, not at', self.ask(at=('d' * 40,)))
        for full in ('v9.8.2', 'v9.8.10', 'v9.10.0', 'v10.0.0'):
            self.assertIn(f'not newer than the full release {full}', self.ask('v9.8.0', full))
        for tag in ('v9.8.2', 'v9.8.2-rc.1', 'main'):
            self.assertIn('is no beta', self.ask(tag=tag))

    def test_it_ends_red_and_no_answer_is_no_yes(self):
        def run(api):
            with (patch.object(signing_logins, 'api', api), patch.object(sys, 'argv', ['beta_ready.py', TAG, COMMIT]),
                  contextlib.redirect_stdout(io.StringIO()) as said):
                runpy.run_path(beta_ready.__file__, run_name='__main__')
            return said.getvalue()
        self.assertIn('can be published', run(lambda path, *_: [COMMIT] if 'matching-refs' in path else []))
        with self.assertRaisesRegex(SystemExit, '^::error::the tag .* is gone'):
            run(lambda *_: [])

        def silent(*_):
            raise RuntimeError("can't be read")
        self.assertRaises(RuntimeError, run, silent)


if __name__ == '__main__':
    unittest.main()
