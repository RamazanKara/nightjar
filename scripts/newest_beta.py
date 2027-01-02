#!/usr/bin/env python3
"""Name a new beta on top of the latest full release's page.

GitHub shows a full release as the latest one, so that page is where players look. The line leads to
the beta; updates stay with the full releases for everybody who didn't turn betas on.
"""

import argparse
import json
import re
import subprocess

LINE = re.compile(r'\A> \*\*Want the newest features first\?[^\n]*\n\s*')


def with_line(body: str, repository: str, tag: str) -> str:
    """`body` with one line for the beta `tag` on top, in place of an earlier beta's."""
    page = f'https://github.com/{repository}/releases/tag/{tag}'
    return (f'> **Want the newest features first? [Try the beta {tag[1:]}]({page}).** '
            f'You only get betas if you choose them.\n\n{LINE.sub("", body)}')


def newer(tag: str, latest: str) -> bool:
    """Whether the beta `tag` comes before a version newer than the full release `latest`."""
    beta = re.fullmatch(r'v(\d+)\.(\d+)\.(\d+)-beta\.\d+', tag)
    full = re.fullmatch(r'v(\d+)\.(\d+)\.(\d+)', latest)
    return bool(beta and full) and tuple(map(int, beta.groups())) > tuple(map(int, full.groups()))


def api(path: str, *options: str, **keywords) -> dict:
    command = ['gh', 'api', f'repos/{path}', *options]
    return json.loads(subprocess.run(command, check=True, capture_output=True, text=True, **keywords).stdout)


def main(repository: str, tag: str) -> None:
    latest = api(f'{repository}/releases/latest')
    if not newer(tag, latest['tag_name']):
        print(f"{latest['tag_name']} stays as it is: {tag} is no beta of a newer version")
        return
    body = with_line(latest['body'] or '', repository, tag)
    api(f"{repository}/releases/{latest['id']}", '--method', 'PATCH', '--input', '-', input=json.dumps({'body': body}))
    print(f"{latest['tag_name']} leads to {tag}")


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('repository', help='such as RamazanKara/nightjar')
    parser.add_argument('tag', help='the beta that came out, such as v8.3.2-beta.3')
    main(**vars(parser.parse_args()))
