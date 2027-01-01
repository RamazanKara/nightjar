"""One SimplySign user across both repositories, including concurrent and repeated runs.

Only the isolated queue jobs can advance Nightjar's signing-turn branch. Its commits
hold just a public workflow run and attempt, never credentials or signing output.
GitHub accepts only a fast-forward from the tip we inspected. Two contenders
starting at that tip make siblings, so at most one can win. Never delete the ref.

A signing job reads its turn again immediately before login. Even if its runner
vanishes, the turn lasts longer than the entire remaining job timeout.
"""
import datetime, json, os, re, subprocess, sys, time
from signing_logins import api, WORKFLOWS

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
    repo, run, attempt = turn['message'].split()
    if repo not in JOBS or not re.fullmatch(r'[1-9]\d*', run) or not re.fullmatch(r'[1-9]\d*', attempt):
        raise RuntimeError('Unrecognized signing turn')
    if age(turn) >= LIMIT:
        return True
    path = f'{repo}/actions/runs/{run}/attempts/{attempt}'
    jobs = api(f'{path}/jobs', f'.jobs[] | select(.name == "{JOBS[repo]}") | {{status, conclusion}} | tojson', '--paginate')
    if jobs:
        [job] = jobs
        # A lost runner may still be working. Give it the whole timeout.
        return job['status'] == 'completed' and job['conclusion'] in ('success', 'failure', 'skipped')
    [status] = api(path, '.status | tojson')
    return status == 'completed'  # Stopped before GitHub even allocated the signing job.


def write(method, path, body, conflict=False):
    done = subprocess.run(['gh', 'api', '-X', method, f'repos/{APP}/git/{path}', '--input', '-'],
                          input=json.dumps(body), capture_output=True, text=True, timeout=60,
                          env=os.environ | {'GH_TOKEN': os.environ['QUEUE_TOKEN']})
    if done.returncode:
        if conflict and re.search(r'HTTP (409|422)\b', done.stderr):
            return None
        raise RuntimeError(f'Could not update signing turn ({method} {path})')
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
    while True:  # Bounded by the queue job's timeout. Never proceed on a timeout or a missing answer.
        turn = current()
        if available(turn) and claim(turn):
            return
        time.sleep(20)


def check():
    turn = current()
    if not turn or turn['message'] != owner() or not datetime.timedelta() <= age(turn) < START:
        raise RuntimeError('No fresh signing turn for this attempt. Run the queue job again with its dependants')


if __name__ == '__main__':
    if sys.argv[1:] != ['wait']:
        sys.exit('Expected wait')
    wait()
