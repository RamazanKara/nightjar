import contextlib, io, pathlib, runpy, subprocess, sys, unittest
from unittest.mock import patch

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import signing_logins

HERE, NIGHTJAR = (repository for repository, _ in signing_logins.WORKFLOWS)


def login(at, conclusion='success'):
    return {'at': at, 'conclusion': conclusion, 'url': f'login of {at}'}


class Logins(unittest.TestCase):
    def failed(self, ours, theirs):
        """`ours` and `theirs`: the runs by their number, each (last change, *logins), None for one that is still going."""
        self.asked = []

        def api(path, pick, *more):
            repository, _, rest = path.partition('/actions/')
            runs = ours if repository == HERE else theirs
            if rest.endswith('/runs'):
                return [{'id': n, 'status': 'completed' if run[0] else 'in_progress', 'updated': run[0] or '0'} for n, run in runs.items()]
            self.asked.append(int(rest.split('/')[1]))
            self.assertIn('filter=all', more)
            return list(runs[self.asked[-1]][1:])
        with patch.object(signing_logins, 'api', api):
            found = signing_logins.failed()
        return found and found['at']

    def test_nothing_stands_against_a_login_after_good_ones(self):
        self.assertIsNone(self.failed({2: ('05', login('05')), 1: ('03', login('03', 'failure'))}, {9: ('04', login('04'))}))
        self.assertIsNone(self.failed({}, {}))
        # Runs that ended before the newest good Signing check aren't asked.
        self.assertEqual(self.asked, [])

    def test_only_a_signing_check_clears_a_failed_login(self):
        for ended in ('failure', 'cancelled', 'timed_out', None):
            with self.subTest(ended):
                bad = login('05', ended)
                self.assertEqual(self.failed({1: ('05', bad)}, {}), '05')
                self.assertEqual(self.failed({1: ('05', bad)}, {9: ('07', login('07')), 8: ('06', login('06'))}), '05')
                self.assertEqual(self.failed({1: ('03', login('03'))}, {9: ('07', login('07')), 8: ('06', bad)}), '05')
                self.assertIsNone(self.failed({2: ('08', login('08')), 1: ('05', bad)}, {9: ('07', login('07'))}))
                self.assertIsNone(self.failed({2: ('08', login('08'))}, {8: ('06', bad)}))

    def test_a_run_that_was_run_again_or_is_still_going_counts_too(self):
        self.assertEqual(self.failed({2: ('05', login('05')), 1: ('09', login('01'), login('09', 'failure'))}, {}), '09')
        self.assertEqual(self.failed({2: ('05', login('05'))}, {1: (None, login('06', 'failure'))}), '06')

    def test_it_ends_red_with_the_way_out_and_when_github_does_not_answer(self):
        script = str(pathlib.Path(signing_logins.__file__))
        answers = {'/runs': '{"id": 1, "status": "completed", "updated": "05"}', '/jobs': '{"at": "05", "conclusion": "failure", "url": "there"}'}

        def run(code):
            return lambda command, **_: subprocess.CompletedProcess(command, code, next(
                text for end, text in answers.items() if command[4].endswith(end)), 'no answer')
        with patch.object(subprocess, 'run', run(0)), self.assertRaises(SystemExit) as stopped:
            runpy.run_path(script, run_name='__main__')
        self.assertRegex(stopped.exception.code, 'there ended with failure.*without keep')
        with patch.object(subprocess, 'run', run(1)), self.assertRaisesRegex(RuntimeError, "can't be read: no answer"):
            runpy.run_path(script, run_name='__main__')
        answers['/jobs'] = ''
        with patch.object(subprocess, 'run', run(0)), contextlib.redirect_stdout(io.StringIO()):
            runpy.run_path(script, run_name='__main__')


if __name__ == '__main__':
    unittest.main()
