"""Pin a checked Nightjar main preparation and verify each download before use."""
import argparse, hashlib, json, os, pathlib, re, subprocess, sys, tempfile, time, zipfile

REPO = 'RamazanKara/nightjar'
ARTIFACTS = {'desktop-linux-x86_64', 'desktop-linux-aarch64', 'desktop-windows-x86_64',
             'desktop-windows-arm64', 'android-candidate', 'webos-release'}
OPTIONAL_ARTIFACTS = {'decky-release', 'android-headset-candidate'}


def api(path):
    return json.loads(subprocess.check_output(['gh', 'api', f'repos/{REPO}/actions/{path}']))


def candidate(commit):
    if not re.fullmatch('[a-f0-9]{40}', commit):
        raise ValueError('Expected a whole commit SHA')
    runs = api(f'workflows/release.yml/runs?branch=main&event=push&head_sha={commit}&per_page=100')['workflow_runs']
    runs = [r for r in runs if r['head_sha'] == commit and r['event'] == 'push' and r['head_branch'] == 'main'
            and r['repository']['id'] == r['head_repository']['id'] and r['path'] == '.github/workflows/release.yml']
    if not runs or runs[0]['status'] != 'completed':
        return None
    run = runs[0]
    if run['conclusion'] != 'success':
        raise ValueError(f"Nightjar preparation {run['id']} ended with {run['conclusion']}. Retry the exact push")
    path = f"runs/{run['id']}"
    jobs = api(f'{path}/jobs?per_page=100')['jobs']
    good = [j['name'].split(' (')[0] for j in jobs if j['conclusion'] == 'success']
    for name, count in [('preflight', 1), ('desktop-windows', 2), ('desktop-linux', 2), ('webos', 2), ('tv-packages', 1), ('android', 1)]:
        if good.count(name) != count:
            raise ValueError(f'Incomplete preparation for {commit} ({name})')
    files = {}
    for item in api(f'{path}/artifacts?per_page=100')['artifacts']:
        name = item['name']
        if name not in ARTIFACTS | OPTIONAL_ARTIFACTS:
            continue
        if name in files or item['expired'] or not re.fullmatch('sha256:[0-9a-f]{64}', item['digest'] or ''):
            raise ValueError(f'Cannot verify artifact {name} in {path}')
        files[name] = dict(id=item['id'], digest=item['digest'])
    if ARTIFACTS - files.keys():
        raise ValueError(f'Missing packages in {path}')
    return dict(commit=commit, run=run['id'], attempt=run['run_attempt'], files=files)


def wait(commit):
    for _ in range(120):
        if result := candidate(commit):
            return result
        print(f'Waiting for the checked mirror to finish preparing {commit}', flush=True)
        time.sleep(20)
    raise ValueError(f'No completed preparation of {commit} within 40 minutes')


def pin(version):
    def git(*args):
        return subprocess.check_output(['git', *args], text=True).strip()
    message = git('log', '-1', '--format=%s')
    if 'prepared packages' not in message:
        # The explicit rebuild path and betas from before main carried the version.
        if not message.startswith(f'Nightjar {version}: only the version and its text, on top of '):
            raise ValueError('Unknown beta tag source')
        return
    parent = git('rev-parse', 'HEAD^')
    if git('log', '-1', '--format=%P') != parent or git('diff', '--name-only', parent, 'HEAD') != 'RELEASE_NOTES.md':
        raise ValueError('The beta tag may add only its release notes')
    result = candidate(parent)
    if not result or message != subject(version, result):
        raise ValueError('The checked preparation no longer matches the beta tag')
    with open(os.environ['GITHUB_OUTPUT'], 'a', encoding='utf-8') as out:
        print('prepared=' + json.dumps(result, separators=(',', ':')), file=out)


def subject(version, pinned):
    digest = hashlib.sha256(json.dumps(pinned, sort_keys=True).encode()).hexdigest()
    return f"Nightjar {version}: prepared packages {pinned['run']} {digest}"


def payload(path):
    """The application entries, independent of APK signing blocks and JAR signatures."""
    result = {}
    with zipfile.ZipFile(path) as files:
        for entry in files.infolist():
            if entry.is_dir() or re.fullmatch(r'META-INF/(MANIFEST[.]MF|[^/]+[.](SF|RSA|DSA|EC))', entry.filename):
                continue
            if entry.filename in result:
                raise ValueError(f'Duplicate entry {entry.filename}')
            with files.open(entry) as data:
                result[entry.filename] = hashlib.file_digest(data, 'sha256').digest()
    if not result:
        raise ValueError(f'No application files in {path}')
    return result


def fetch(prefix, destination):
    pinned = json.loads(os.environ['PREPARED'])
    if candidate(pinned['commit']) != pinned:
        raise ValueError('Preparation changed after preflight')
    for name, item in pinned['files'].items():
        if not name.startswith(prefix):
            continue
        with tempfile.TemporaryFile() as out:
            subprocess.run(['gh', 'api', f"repos/{REPO}/actions/artifacts/{item['id']}/zip"], stdout=out, check=True)
            out.seek(0)
            if 'sha256:' + hashlib.file_digest(out, 'sha256').hexdigest() != item['digest']:
                raise ValueError(f'{name} does not match the pinned digest')
            with zipfile.ZipFile(out) as files:
                for file in files.namelist():
                    if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._+-]*', file) or (pathlib.Path(destination) / file).exists():
                        raise ValueError(f'Unexpected path in {name}')
                    files.extract(file, destination)
        print(f"Verified {name}, run {pinned['run']}, artifact {item['id']}, {item['digest']}")


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['pin', 'compare', 'android-candidate', 'android-headset-candidate',
                                           'desktop-linux-', 'desktop-windows-', 'webos-release', 'decky-release'])
    parser.add_argument('source')
    parser.add_argument('destination', nargs='?')
    args = parser.parse_args()
    if args.action == 'pin':
        pin(args.source)
    elif args.action == 'compare' and not args.destination:
        parser.error('expected a signed file')
    elif args.action == 'compare':
        if payload(args.source) != payload(args.destination):
            sys.exit('Signing changed the Android payload')
    else:
        fetch(args.action, args.source)
