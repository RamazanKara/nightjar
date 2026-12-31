"""Refuses a beta that can't be published any more, before release.yml logs in to the signing account and before it publishes.

  python scripts/beta_ready.py <tag> <commit>

Ends with 0 only while the beta's tag points at this commit and no full release is as new. release.yml's job `clean` deletes the
tag of a beta that failed, and Rubylight's daily beta gives its number to the next one, so running the old run again must stop
here. Rubylight's own betas ask the same (rust/release/beta.py, `ready`). Needs `gh`. It only reads.
"""
import argparse, re, sys
from signing_logins import api

REPOSITORY = 'RamazanKara/nightjar'


def key(tag):
    """A full release's version or the one a beta leads to, None for any other tag."""
    found = re.fullmatch(r'v(\d+)\.(\d+)\.(\d+)(?:-beta\.\d+)?', tag)
    return found and tuple(map(int, found.groups()))


def refusal(tag, commit):
    """Why the beta must stop, or None."""
    if not ('-' in tag and key(tag)):
        return f'{tag} is no beta'
    at = api(f'{REPOSITORY}/git/matching-refs/tags/{tag}', f'.[] | select(.ref == "refs/tags/{tag}") | .object.sha | tojson')
    if at != [commit]:
        return (f'the tag {tag} is {f"at {at[0]}" if at else "gone"}, not at {commit}. This beta failed and was cleared away: '
                "Rubylight's next Daily beta has its changes, so don't run this one again")
    for full in api(f'{REPOSITORY}/releases', '.[] | select((.draft or .prerelease) | not) | .tag_name | tojson', '--paginate'):
        if '-' not in full and key(full) and key(full) >= key(tag):
            return f'{tag} is not newer than the full release {full}'
    return None


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('tag')
    parser.add_argument('commit')
    args = parser.parse_args()
    if why := refusal(args.tag, args.commit):
        sys.exit(f'::error::{why}')
    print(f'{args.tag} can be published')
