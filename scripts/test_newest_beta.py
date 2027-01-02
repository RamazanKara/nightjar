"""The line that leads from the latest full release to the newest beta."""

import unittest

import newest_beta


class NewestBeta(unittest.TestCase):
    def test_one_line_on_top_and_the_page_stays_as_it_was(self):
        for page in ('**New.** One\n\n- Two\n', '**New.** One\r\n\r\n- Two\r\n', ''):
            first = newest_beta.with_line(page, 'RamazanKara/nightjar', 'v8.3.2-beta.3')
            self.assertTrue(first.startswith('> **Want the newest features first? [Try the beta 8.3.2-beta.3]'
                                             '(https://github.com/RamazanKara/nightjar/releases/tag/v8.3.2-beta.3).**'))
            self.assertTrue(first.endswith('\n\n' + page))
            # GitHub may hand the page back with its own line ends.
            for stored in (first, first.replace('\r\n', '\n').replace('\n', '\r\n')):
                second = newest_beta.with_line(stored, 'RamazanKara/nightjar', 'v8.3.2-beta.4')
                self.assertEqual(second.count('Want the newest'), 1)
                self.assertNotIn('beta.3', second)
                self.assertEqual(second.split('\n\n', 1)[1].replace('\r', ''), page.replace('\r', ''))

    def test_only_a_beta_of_a_newer_version_is_named(self):
        self.assertTrue(newest_beta.newer('v8.3.2-beta.3', 'v8.3.1'))
        self.assertTrue(newest_beta.newer('v9.0.0-beta.1', 'v8.10.0'))
        for tag, latest in (('v8.3.2-beta.3', 'v8.3.2'), ('v8.3.2', 'v8.3.1'), ('headset-alpha-9.0.0', 'v8.3.1')):
            self.assertFalse(newest_beta.newer(tag, latest), tag)


if __name__ == '__main__':
    unittest.main()
