"""Refuses another login to the Certum account after one that failed, until the maintainer cleared it.

  python scripts/signing_logins.py

Wrong codes lock the account, which Rubylight's signing-check.yml and Nightjar's release.yml share. So after a login step
that failed, was cancelled or broke off, in either of them, this ends with 1. Only a later Signing check of Rubylight that
logged in clears it, whatever Nightjar's runs did since. The maintainer looks at the account, then starts one without
`keep`, the only kind of run that logs in without asking here. Both workflows ask right before their login, so a run that
waited in line stops by itself, and so does Rubylight's daily beta before it starts one. Needs `gh`. It only reads.
"""
import json, subprocess, sys

STEP = 'Log in to SimplySign'
SIGNING_CHECK = ('RamazanKara/Rubylight', 'signing-check.yml')
WORKFLOWS = (SIGNING_CHECK, ('RamazanKara/nightjar', 'release.yml'))
# A step without a conclusion that has begun is a login too: its runner may have been lost in the middle of it.
PICK = (f'.jobs[] | .html_url as $url | .steps[]? | select(.name == "{STEP}" and .conclusion != "skipped" and (.conclusion or .started_at)) '
        '| {at: (.completed_at // .started_at), conclusion, url: $url} | tojson')


def api(path, pick, *more):
    done = subprocess.run(['gh', 'api', '-X', 'GET', f'repos/{path}', '--jq', pick, '-F', 'per_page=100', *more],
                          capture_output=True, text=True, encoding='utf-8', timeout=120)
    if done.returncode:
        raise RuntimeError(f"{path} can't be read: {done.stderr.strip()}")
    return [json.loads(line) for line in done.stdout.splitlines() if line]


def failed():
    """The newest login that failed and that no later Signing check cleared, or None."""
    cleared, bad = '', []
    for repository, workflow in WORKFLOWS:
        runs = api(f'{repository}/actions/workflows/{workflow}/runs', '.workflow_runs[] | {id, status, updated: .updated_at} | tojson')
        # By their last change, because a run that was re-run logs in again under its old place in the list.
        for run in sorted(runs, key=lambda run: (run['status'] != 'completed', run['updated']), reverse=True):
            if run['status'] == 'completed' and run['updated'] < cleared:
                break
            for login in api(f'{repository}/actions/runs/{run["id"]}/jobs', PICK, '-f', 'filter=all', '--paginate'):
                if login['conclusion'] != 'success':
                    bad.append(login)
                elif (repository, workflow) == SIGNING_CHECK:
                    cleared = max(cleared, login['at'])
    return max((login for login in bad if login['at'] > cleared), key=lambda login: login['at'], default=None)


def refusal():
    login = failed()
    return login and (f'the login {login["url"]} ended with {login["conclusion"] or "no result"}. Wrong codes lock the account, so no login was '
                      'used. The maintainer looks at the account first, then a Signing check of Rubylight without keep that logs in clears this')


if __name__ == '__main__':
    if why := refusal():
        sys.exit(f'::error::{why}')
    print('No failed login since the last Signing check that logged in')
