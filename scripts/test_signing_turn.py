"""Simulate two jobs starting from the same Git ref, and a lost signing runner."""
import datetime, os, pathlib, sys, unittest
from unittest.mock import patch

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import signing_turn as queue


class Turn(unittest.TestCase):
    def setUp(self):
        env = patch.dict(os.environ, GITHUB_REPOSITORY=queue.HOST, GITHUB_RUN_ID='42', GITHUB_RUN_ATTEMPT='1')
        env.start()
        self.addCleanup(env.stop)
        self.turn = dict(message=queue.owner(), tree='tree', sha='old', date='now')

    def test_only_one_sibling_can_advance_the_tip_even_in_the_same_second(self):
        for old in (None, self.turn):
            tip = old and old['sha']
            parent = {}

            def write(method, path, body, conflict=False):
                nonlocal tip
                if path == 'trees':
                    return {'sha': 'tree'}
                if path == 'commits':
                    self.assertEqual(body['parents'], ['old'] if old else [])
                    parent[body['message']] = body['parents']
                    return {'sha': body['message']}
                self.assertTrue(conflict)
                if old:
                    self.assertEqual((method, path, body['force']), ('PATCH', 'refs/heads/signing-turn', False))
                else:
                    self.assertEqual((method, path, body['ref']), ('POST', 'refs', 'refs/heads/signing-turn'))
                if tip and tip not in parent[body['sha']]:
                    return None
                tip = body['sha']
                return {'object': {'sha': tip}}

            with patch.object(queue, 'write', write):
                self.assertTrue(queue.claim(old))
                with patch.dict(os.environ, GITHUB_REPOSITORY=queue.APP):
                    self.assertFalse(queue.claim(old))

    def test_no_reuse_of_an_old_attempt_or_a_turn_that_started_too_late(self):
        with patch.object(queue, 'current', return_value=self.turn), patch.object(queue, 'age', return_value=queue.MINUTE) as age:
            queue.check()
            with patch.dict(os.environ, GITHUB_RUN_ATTEMPT='2'), self.assertRaises(RuntimeError):
                queue.check()
            age.return_value = queue.START
            with self.assertRaises(RuntimeError):
                queue.check()

    def test_wait_for_the_exact_attempt_and_for_a_lost_runner(self):
        with patch.object(queue, 'age', return_value=queue.MINUTE) as age, patch.object(queue, 'api') as api:
            for status, conclusion, free in [('in_progress', None, False), ('completed', 'success', True),
                                             ('completed', 'cancelled', False), ('completed', 'timed_out', False)]:
                api.return_value = [dict(status=status, conclusion=conclusion)]
                self.assertEqual(queue.available(self.turn), free)
                self.assertIn('runs/42/attempts/1/jobs', api.call_args.args[0])
            api.side_effect = RuntimeError('unavailable')
            with self.assertRaises(RuntimeError):
                queue.available(self.turn)
            age.return_value = queue.LIMIT
            self.assertTrue(queue.available(self.turn))
            self.assertGreater(queue.LIMIT - queue.START, 40 * queue.MINUTE)

    def test_cancelled_before_the_sign_job(self):
        with patch.object(queue, 'age', return_value=queue.MINUTE), patch.object(queue, 'api', side_effect=[[], ['completed']]):
            self.assertTrue(queue.available(self.turn))

    def test_disconnect_is_a_failure_but_only_a_clean_end_releases_early(self):
        job = dict(status='completed', conclusion='failure', runner_id=9,
                   steps=[dict(name=queue.STEP, conclusion='success')])
        with patch.object(queue, 'age', return_value=queue.MINUTE), patch.object(queue, 'api', return_value=[job]):
            self.turn['date'] = 'now'
            self.assertFalse(queue.available(self.turn))
            job['steps'].append(dict(name='Complete job', conclusion='success'))
            self.assertTrue(queue.available(self.turn))
            job['steps'] = [dict(name=queue.STEP, conclusion='skipped', started_at=None)]
            self.assertTrue(queue.available(self.turn))

    def test_bad_timestamps_and_expiry_of_damaged_tip(self):
        with patch.object(queue, 'current', return_value=self.turn), patch.object(queue, 'age', return_value=-3 * queue.MINUTE) as age:
            with self.assertRaises(RuntimeError):
                queue.check()
            with self.assertRaisesRegex(RuntimeError, 'future'):
                queue.available(self.turn)
            self.turn['message'] = 'damaged'
            age.return_value = queue.MINUTE
            self.assertFalse(queue.available(self.turn))
            age.return_value = queue.LIMIT
            self.assertTrue(queue.available(self.turn))

    def test_wait_rechecks_after_a_502_and_never_takes_a_busy_turn(self):
        self.turn['message'] = f'{queue.HOST} 42 2'
        with (patch.object(queue, 'current', side_effect=[RuntimeError('HTTP 502'), self.turn, None]),
              patch.object(queue, 'available', side_effect=[False, True]),
              patch.object(queue, 'claim', return_value=True) as claim, patch.object(queue.time, 'sleep')):
            queue.wait()
            claim.assert_called_once_with(None)

    def test_a_lost_patch_response_does_not_make_the_attempt_wait_for_itself(self):
        for error in (RuntimeError('HTTP 502'), queue.subprocess.TimeoutExpired('gh', 60)):
            with (patch.object(queue, 'current', side_effect=[None, self.turn]),
                  patch.object(queue, 'age', return_value=queue.MINUTE),
                  patch.object(queue, 'claim', side_effect=error) as claim,
                  patch.object(queue.time, 'sleep') as sleep):
                queue.wait()
                claim.assert_called_once_with(None)
                sleep.assert_called_once_with(20)

    def test_a_forbidden_write_stops_at_once(self):
        with (patch.object(queue, 'current', return_value=None),
              patch.object(queue, 'claim', side_effect=RuntimeError('HTTP 403')) as claim,
              patch.object(queue.time, 'sleep') as sleep, self.assertRaisesRegex(RuntimeError, '403')):
            queue.wait()
        claim.assert_called_once_with(None)
        sleep.assert_not_called()

    def test_rules_and_errors_are_not_conflicts(self):
        with patch.dict(os.environ, QUEUE_TOKEN=''), patch.object(queue.subprocess, 'run') as command:
            command.return_value.returncode = 1
            for error in ('HTTP 403', 'HTTP 500', 'Repository rule violations found (HTTP 422)'):
                command.return_value.stderr = error
                with self.assertRaises(RuntimeError):
                    queue.write('PATCH', 'refs', {}, conflict=True)
            command.return_value.stderr = 'Update is not a fast forward (HTTP 422)'
            self.assertIsNone(queue.write('PATCH', 'refs', {}, conflict=True))
