import base64, contextlib, datetime, io, pathlib, runpy, subprocess, sys, unittest
from unittest.mock import patch

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import signing_logins

HERE, NIGHTJAR = (repository for repository, _ in signing_logins.WORKFLOWS)


def day(n):
    """The n-th day, as GitHub writes a time."""
    return (datetime.datetime(2026, 1, 1) + datetime.timedelta(n)).strftime('%Y-%m-%dT%H:%M:%SZ')


def login(at, conclusion='success'):
    return {'at': day(at), 'conclusion': conclusion, 'url': f'login of {at}'}


class Logins(unittest.TestCase):
    def ask(self, ours, theirs, call=signing_logins.failed, started=None):
        """`ours` and `theirs`: the runs by their number, each (last change, *logins, made=day), None for one still going."""
        self.asked, self.read = [], []

        def api(path, pick, *more):
            repository, _, rest = path.partition('/actions/')
            runs = ours if repository == HERE else theirs
            if rest.endswith('/runs'):
                page = int(more[1].removeprefix('page='))
                self.read.append((repository, page))
                every = [{'id': n, 'status': 'completed' if run[0] is not None else 'in_progress', 'updated': day(run[0] or 0),
                          'created': day(made.get(n, run[0] or 0))} for n, run in runs.items()]
                return sorted(every, key=lambda run: run['created'], reverse=True)[(page - 1) * 100:page * 100]
            if rest == 'runs/77':
                return [day(started)]
            self.asked.append(int(rest.split('/')[1]))
            self.assertIn('filter=all', more)
            return list(runs[self.asked[-1]][1:])
        made = getattr(self, 'made', {})
        with patch.object(signing_logins, 'api', api):
            return call()

    def failed(self, ours, theirs):
        found = self.ask(ours, theirs)
        return found and found['url'].removeprefix('login of ')

    def test_nothing_stands_against_a_login_after_good_ones(self):
        self.assertIsNone(self.failed({2: (5, login(5)), 1: (3, login(3, 'failure'))}, {9: (4, login(4))}))
        self.assertIsNone(self.failed({}, {}))
        # Runs that ended before the newest good Signing check aren't asked.
        self.assertEqual(self.asked, [])

    def test_only_a_signing_check_clears_a_failed_login(self):
        for ended in ('failure', 'cancelled', 'timed_out', None):
            with self.subTest(ended):
                bad = login(5, ended)
                self.assertEqual(self.failed({1: (5, bad)}, {}), '5')
                self.assertEqual(self.failed({1: (5, bad)}, {9: (7, login(7)), 8: (6, login(6))}), '5')
                self.assertEqual(self.failed({1: (3, login(3))}, {9: (7, login(7)), 8: (6, bad)}), '5')
                self.assertIsNone(self.failed({2: (8, login(8)), 1: (5, bad)}, {9: (7, login(7))}))
                self.assertIsNone(self.failed({2: (8, login(8))}, {8: (6, bad)}))

    def test_a_run_that_was_run_again_or_is_still_going_counts_too(self):
        self.assertEqual(self.failed({2: (5, login(5)), 1: (9, login(1), login(9, 'failure'))}, {}), '9')
        self.assertEqual(self.failed({2: (5, login(5))}, {1: (None, login(6, 'failure'))}), '6')

    def test_a_run_without_keep_is_refused_only_for_a_login_that_failed_after_it_was_started(self):
        for started, refused in ((4, True), (5, True), (6, False)):
            why = self.ask({1: (5, login(5, 'failure'))}, {}, lambda: signing_logins.refusal(77), started)
            self.assertEqual(bool(why), refused, started)
        # Every other run is refused whenever it was started.
        self.assertIn('login of 5', self.ask({1: (5, login(5, 'failure'))}, {}, signing_logins.refusal))
        self.assertIsNone(self.ask({1: (5, login(5))}, {}, lambda: signing_logins.refusal(77), 4))

    def test_active_login_waits_for_a_definite_result_even_for_clearance(self):
        for run in (None, 77):
            with self.assertRaisesRegex(RuntimeError, 'in progress'):
                self.ask({}, {9: (None, login(5, None) | {'active': True})}, lambda: signing_logins.refusal(run), 6)
        self.assertIn('no result', self.ask({}, {9: (6, login(5, None))}, signing_logins.refusal))

    def test_both_guards_are_required_and_the_cli_checks_its_turn(self):
        import signing_turn
        with patch.object(signing_logins, 'api') as api:
            guards = ['signing_turn.py wait', 'signing_logins.py --turn']
            for text in ['', *guards, ' '.join(guards)]:
                api.return_value = [base64.b64encode(text.encode()).decode()]
                self.assertEqual(signing_logins.coordinated(HERE, 'x', 'abc'), text == ' '.join(guards))
        script = signing_logins.__file__
        with (patch.object(sys, 'argv', [script, '--turn']), patch.object(signing_turn, 'check') as check,
              patch.object(subprocess, 'run', return_value=subprocess.CompletedProcess([], 0, '', ''))):
            runpy.run_path(script, run_name='__main__')
            check.assert_called_once_with()

    def test_legacy_cli_sees_an_old_rerun_on_the_second_page(self):
        import json
        script = signing_logins.__file__
        now = datetime.datetime.now(datetime.timezone.utc)
        def run(command, **_):
            if 'page=1' in command:
                rows = [dict(status='completed', created=now.isoformat())] * 100
            elif 'page=2' in command:
                rows = [dict(status='in_progress', head_sha='old', created=(now - datetime.timedelta(days=26)).isoformat())]
            else:
                self.assertIn('?ref=old', command[4])
                rows = ['']
            return subprocess.CompletedProcess(command, 0, '\n'.join(map(json.dumps, rows)), '')
        with (patch.object(sys, 'argv', [script, '--legacy-host']), patch.object(subprocess, 'run', run),
              self.assertRaisesRegex(SystemExit, 'without the shared queue')):
            runpy.run_path(script, run_name='__main__')

    def test_a_failure_counts_after_any_number_of_newer_runs(self):
        newer = {n: (100 + n / 1000,) for n in range(10, 260)}
        self.assertEqual(self.failed({1: (50, login(50))}, {**newer, 9: (90, login(90, 'failure'))}), '90')
        self.assertEqual(self.read, [(HERE, 1), (NIGHTJAR, 1), (NIGHTJAR, 2), (NIGHTJAR, 3)])
        # As far back as a run may have been made that was run again since the clearing login, and no further.
        old = {n: (60 - n / 100,) for n in range(1000, 1400)}
        self.made = {9: 25}
        between = {n: (30 + n / 100,) for n in range(10, 260)}
        self.assertEqual(self.failed({1: (50, login(50))}, {**between, 9: (90, login(90, 'failure'))}), '90')
        self.failed({1: (99, login(99))}, {**newer, **old})
        self.assertEqual(self.read[-1], (NIGHTJAR, 3))

    def test_it_refuses_when_it_cannot_look_far_enough(self):
        many = {n: (100 + n / 10000,) for n in range(signing_logins.PAGES * 100 + 1)}
        with self.assertRaisesRegex(RuntimeError, "can't be told"):
            self.failed({}, many)

    def main(self, script):
        with patch.object(sys, 'argv', [script]):
            runpy.run_path(script, run_name='__main__')

    def test_it_ends_red_with_the_way_out_and_when_github_does_not_answer(self):
        script = str(pathlib.Path(signing_logins.__file__))
        answers = {'/runs': '{"id": 1, "status": "completed", "updated": "2026-01-05T00:00:00Z", "created": "2026-01-05T00:00:00Z"}', '/jobs': '{"at": "2026-01-05T00:00:00Z", "conclusion": "failure", "url": "there"}'}

        def run(code):
            return lambda command, **_: subprocess.CompletedProcess(command, code, next(
                text for end, text in answers.items() if command[4].endswith(end)), 'no answer')
        with patch.object(subprocess, 'run', run(0)), self.assertRaises(SystemExit) as stopped:
            self.main(script)
        self.assertRegex(stopped.exception.code, 'there ended with failure.*without keep')
        with patch.object(subprocess, 'run', run(1)), self.assertRaisesRegex(RuntimeError, "can't be read: no answer"):
            self.main(script)
        answers['/jobs'] = ''
        with patch.object(subprocess, 'run', run(0)), contextlib.redirect_stdout(io.StringIO()):
            self.main(script)


if __name__ == '__main__':
    unittest.main()
