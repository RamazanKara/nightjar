"""One SimplySign user across both repositories, including concurrent and repeated runs.

Only the isolated queue jobs can advance Nightjar's signing-turn branch. Its commits
hold just a public workflow run and attempt, never credentials or signing output.
GitHub accepts only a fast-forward from the tip we inspected. Two contenders
starting at that tip make siblings, so at most one can win. Never delete the ref.

A signing job reads its turn again immediately before login. Even if its runner
vanishes, the turn lasts longer than the entire remaining job timeout.
"""
import datetime, json, os, re, subprocess, sys, time
from signing_logins import api, STEP, WORKFLOWS

HOST, APP = (repo for repo, _ in WORKFLOWS)
JOBS = {HOST: 'sign', APP: 'sign-windows'}
REF = 'heads/signing-turn'
MINUTE = datetime.timedelta(minutes=1)
START = 10 * MINUTE
LIMIT = 55 * MINUTE  # 10 minutes to start + at most 40 minutes on Windows + margin.


def owner():
    repo = os.environ['GITHUB_REPOSITORY']
    if repo not in JOBS:
        raise RuntimeError('Unknown signing repository')
    return f"{repo} {int(os.environ['GITHUB_RUN_ID'])} {int(os.environ['GITHUB_RUN_ATTEMPT'])}"


def current():
    refs = api(f'{APP}/git/matching-refs/{REF}', f'.[] | select(.ref == "refs/{REF}") | .object.sha | tojson')
    if not refs:
        return None
    [sha] = refs
    [commit] = api(f'{APP}/git/commits/{sha}', '{message, date: .committer.date, tree: .tree.sha} | tojson')
    return dict(commit, sha=sha)


def age(turn):
    return datetime.datetime.now(datetime.timezone.utc) - datetime.datetime.fromisoformat(turn['date'])


def available(turn):
    if not turn:
        return True
    elapsed = age(turn)
    if elapsed < -2 * MINUTE:
        raise RuntimeError('Signing turn is dated in the future. Inspect the branch and runner clock')
    if elapsed >= LIMIT:
        print('Signing turn expired. For a damaged tip inspect the branch history and follow the release README.')
        return True
    parts = turn['message'].split()
    if len(parts) != 3 or parts[0] not in JOBS or not all(re.fullmatch(r'[1-9]\d*', n) for n in parts[1:]):
        print('Unrecognized signing turn. Check the branch history. Wait 55 minutes from its creation.', flush=True)
        return False
    repo, run, attempt = parts
    path = f'{repo}/actions/runs/{run}/attempts/{attempt}'
    jobs = api(f'{path}/jobs', f'.jobs[] | select(.name == "{JOBS[repo]}") | '
               '{status, conclusion, runner_id, steps: [.steps[]? | {name, conclusion, started_at}]} | tojson', '--paginate')
    if jobs:
        [job] = jobs
        state = job['conclusion'] or job['status']
        if job['status'] == 'completed':
            if state in ('success', 'skipped'):
                return True
            # A disconnected runner can report failure even while it continues signing.
            if not job.get('runner_id') and job.get('steps') == []:
                return True
            for step in job.get('steps', []):
                if step['name'] == STEP and step['conclusion'] == 'skipped' and not step['started_at']:
                    return True
                if step['name'] == 'Complete job' and step['conclusion'] == 'success':
                    return True
    else:
        [state] = api(path, '.status | tojson')
        if state == 'completed':
            return True
    print(f"Waiting for https://github.com/{path} ({state}), holder since {turn['date']}, "
          f"{(LIMIT - elapsed).total_seconds() // 60:.0f} minutes left at most", flush=True)
    return False


def write(method, path, body, conflict=False):
    done = subprocess.run(['gh', 'api', '-X', method, f'repos/{APP}/git/{path}', '--input', '-'],
                          input=json.dumps(body), capture_output=True, text=True, timeout=60,
                          env=os.environ | {'GH_TOKEN': os.environ['QUEUE_TOKEN']})
    if done.returncode:
        status = re.search(r'HTTP [0-9]{3}', done.stderr)
        if (conflict and status and status[0] in ('HTTP 409', 'HTTP 422')
                and re.search(r'not a fast[- ]forward|reference already exists', done.stderr, re.I)):
            return None
        raise RuntimeError(f"Could not update signing turn ({method} {path}, "
                           f"{status[0] if status else 'no status'}). Check branch rules and permissions")
    return json.loads(done.stdout)


def claim(turn):
    if turn:
        tree, parents = turn['tree'], [turn['sha']]
    else:
        tree = write('POST', 'trees', {'tree': [dict(path='README', mode='100644', type='blob',
                                                       content='Signing queue. Do not edit or delete this branch.')]})['sha']
        parents = []
    sha = write('POST', 'commits', dict(message=owner(), tree=tree, parents=parents))['sha']
    if turn:
        result = write('PATCH', f'refs/{REF}', dict(sha=sha, force=False), conflict=True)
    else:
        result = write('POST', 'refs', dict(ref=f'refs/{REF}', sha=sha), conflict=True)
    return result is not None and result['object']['sha'] == sha


def wait():
    failures = 0
    while True:  # Bounded by the queue job's timeout.
        try:
            turn = current()
            # The ref may have advanced even though the PATCH response was lost.
            if fresh(turn) or (available(turn) and claim(turn)):
                print('Signing turn acquired')
                return
            failures = 0
        except (RuntimeError, subprocess.TimeoutExpired) as reason:
            failures += 1
            if failures >= 4 or (isinstance(reason, RuntimeError) and not re.search(r'HTTP 5\d\d', str(reason))):
                raise
            print('GitHub temporarily unavailable. Checking the signing turn again.', flush=True)
        time.sleep(20)


def fresh(turn):
    return turn and turn['message'] == owner() and datetime.timedelta() <= age(turn) < START


def check():
    if not fresh(current()):
        raise RuntimeError('No fresh signing turn for this attempt. Run the queue job again with its dependants')


if __name__ == '__main__':
    if sys.argv[1:] != ['wait']:
        sys.exit('Expected wait')
    wait()
