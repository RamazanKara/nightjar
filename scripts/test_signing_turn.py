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
        self.turn = dict(message=queue.owner(), tree='tree', sha='old')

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
