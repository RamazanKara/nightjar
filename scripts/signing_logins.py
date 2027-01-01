"""Refuses another login to the Certum account after one that failed, until the maintainer cleared it.

  python scripts/signing_logins.py [--run <number of a Signing check without keep>]

Wrong codes lock the account, which Rubylight's signing-check.yml and Nightjar's release.yml share. So after a login step
that failed, was cancelled or broke off, in either of them, this ends with 1. Only a later Signing check of Rubylight that
logged in clears it, whatever Nightjar's runs did since. The maintainer looks at the account, then starts one without
`keep`. That one asks with --run and is refused only for a login that failed after it was started: it may have waited in
line since before anybody could look. Both workflows ask right before their login, so a run that
waited in line stops by itself, and so does Rubylight's daily beta before it starts one. Needs `gh`. It only reads.
"""
import argparse, base64, datetime, json, subprocess, sys

STEP = 'Log in to SimplySign'
SIGNING_CHECK = ('RamazanKara/Rubylight', 'signing-check.yml')
WORKFLOWS = (SIGNING_CHECK, ('RamazanKara/nightjar', 'release.yml'))
# GitHub lists runs by the day they were made and lets them be run again for 30 days.
AGAIN = datetime.timedelta(days=31)
PAGES = 20
# A step without a conclusion that has begun is a login too: its runner may have been lost in the middle of it.
PICK = (f'.jobs[] | .html_url as $url | .status as $job | .steps[]? | select(.name == "{STEP}" and .conclusion != "skipped" and (.conclusion or .started_at)) '
        '| {at: (.completed_at // .started_at), conclusion, url: $url, active: ($job != "completed" and .conclusion == null)} | tojson')


def api(path, pick, *more):
    done = subprocess.run(['gh', 'api', '-X', 'GET', f'repos/{path}', '--jq', pick, '-F', 'per_page=100', *more],
                          capture_output=True, text=True, encoding='utf-8', timeout=120)
    if done.returncode:
        raise RuntimeError(f"{path} can't be read: {done.stderr.strip()}")
    return [json.loads(line) for line in done.stdout.splitlines() if line]


def pages(repository, workflow, cleared):
    """The workflow's runs, page by page, as far back as one may have logged in after `cleared()`."""
    for page in range(1, PAGES + 1):
        runs = api(f'{repository}/actions/workflows/{workflow}/runs',
                   '.workflow_runs[] | {id, status, head_sha, created: .created_at, updated: .updated_at} | tojson', '-F', f'page={page}')
        yield runs
        if len(runs) < 100:
            return
        if cleared() and time(runs[-1]['created']) < time(cleared()) - AGAIN:
            return
    raise RuntimeError(f"{workflow} of {repository} has more than {PAGES * 100} runs since the last Signing check that logged in, so "
                       "whether a login failed can't be told. No login was used")


def time(text):
    return datetime.datetime.fromisoformat(text)


def coordinated(repository, workflow, sha):
    """Old reruns have their old workflow. Keep the whole-run exclusion for them."""
    [content] = api(f'{repository}/contents/.github/workflows/{workflow}?ref={sha}', '.content | tojson')
    workflow = base64.b64decode(content)
    return b'signing_turn.py wait' in workflow and b'signing_logins.py --turn' in workflow


def active(repository, workflow):
    now = datetime.datetime.now(datetime.timezone.utc).isoformat()
    for runs in pages(repository, workflow, lambda: now):
        yield from (run for run in runs if run['status'] != 'completed')


def legacy_host():
    repository, workflow = SIGNING_CHECK
    for run in active(repository, workflow):
        if not coordinated(repository, workflow, run['head_sha']):
            sys.exit('A Signing check without the shared queue is still running')


def failed():
    """The newest login that failed and that no later Signing check cleared, or None."""
    cleared, bad = '', []
    for repository, workflow in WORKFLOWS:
        for runs in pages(repository, workflow, lambda: cleared):
            # By their last change, because a run that was run again logs in again under its old place in the list.
            for run in sorted(runs, key=lambda run: (run['status'] != 'completed', run['updated']), reverse=True):
                if run['status'] == 'completed' and run['updated'] < cleared:
                    break
                for login in api(f'{repository}/actions/runs/{run["id"]}/jobs', PICK, '-f', 'filter=all', '--paginate'):
                    if login['conclusion'] != 'success':
                        bad.append(login)
                    elif (repository, workflow) == SIGNING_CHECK:
                        cleared = max(cleared, login['at'])
    return max((login for login in bad if login['at'] > cleared), key=lambda login: login['at'], default=None)


def refusal(run=None):
    """Why no login may follow now, or None. `run`: the Signing check without keep that asks for itself."""
    login = failed()
    if login and login.get('active'):
        # The beta planner can ask again. A signer must never proceed on a partial answer.
        raise RuntimeError('A login is still in progress')
    if login and run:
        [started] = api(f'{SIGNING_CHECK[0]}/actions/runs/{run}', '.run_started_at | tojson')
        if login['at'] < started:
            return None
    return login and (f'the login {login["url"]} ended with {login["conclusion"] or "no result"}. Wrong codes lock the account, so no login was '
                      'used. The maintainer looks at the account first, then starts a Signing check of Rubylight without keep: once it has '
                      'logged in, this is cleared')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--run', type=int)
    parser.add_argument('--turn', action='store_true')
    parser.add_argument('--legacy-host', action='store_true')
    args = parser.parse_args()
    if args.legacy_host:
        legacy_host()
        sys.exit(0)
    if why := refusal(args.run):
        sys.exit(f'::error::{why}')
    if args.turn:
        import signing_turn
        signing_turn.check()
    print('No failed login stands against this one')
