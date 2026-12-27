#!/usr/bin/env python3
"""Offline, revision-paired upstream intake. No fetch/pull/reset in the source tree."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
STORE = ROOT / '.upstream'
PACKAGES = ('metal2vulkan', 'metal2vulkan-runtime', 'metal2vulkan-air')
FILES = ('Cargo.toml', 'Cargo.lock')


def run(*args, cwd=ROOT):
    return subprocess.check_output(args, cwd=cwd, text=True).strip()


def require(ok, reason):
    if not ok:
        raise SystemExit(reason)


def pin(manifest):
    matches = re.findall(r'^(metal2vulkan(?:-runtime)?)\s*=\s*\{\s*path\s*=\s*"\.upstream/([0-9a-f]{40})/crates/\1"\s*\}\s*$', manifest, re.M)
    require(len(matches) == 2 and {m[0] for m in matches} == set(PACKAGES[:2]) and
            matches[0][1] == matches[1][1], 'expected translator and runtime from one full SHA')
    return matches[0][1]


def verify_tree(path, rev):
    require(not path.is_symlink() and (path / '.git').is_dir(), 'not an isolated checkout')
    require(run('git', 'rev-parse', 'HEAD', cwd=path) == rev, 'wrong snapshot revision')
    require(not run('git', 'status', '--porcelain', '--ignored', '--untracked-files=all', cwd=path),
            'snapshot modified; refusing to overwrite or use it')


def prepare(source, rev):
    path = STORE / rev
    if not path.exists():
        require(source.is_dir(), 'provide a local metal2vulkan repository with --source')
        require(run('git', 'rev-parse', '--verify', rev + '^{commit}', cwd=source) == rev,
                'revision missing from local source')
        with tempfile.TemporaryDirectory(dir=STORE) as temp:
            fresh = Path(temp) / 'snapshot'
            run('git', 'init', '-q', fresh)
            run('git', 'fetch', '--quiet', '--no-tags', '--depth=1', str(source), rev, cwd=fresh)
            run('git', 'checkout', '-q', '--detach', rev, cwd=fresh)
            verify_tree(fresh, rev)
            fresh.rename(path)
    verify_tree(path, rev)


def metadata(root, locked=True):
    host = re.search(r'^host: (.+)$', run('rustc', '-vV'), re.M).group(1)
    flags = ['--locked'] if locked else []
    return json.loads(run('cargo', 'metadata', '--offline', *flags, '--filter-platform', host,
                          '--format-version', '1', cwd=root))


def verify_graph(root, rev):
    data = metadata(root)
    for name in PACKAGES:
        actual = [Path(p['manifest_path']).resolve() for p in data['packages'] if p['name'] == name]
        expected = (STORE / rev / 'crates' / name / 'Cargo.toml').resolve()
        require(actual == [expected], f'{name}: missing, duplicated, or wrong source: {actual}')


def publish(files):
    # Each file is replaced on the same volume. Keep an exact recovery pair even
    # if power is lost between renames. No plugin, source or system file is touched.
    backup = Path(tempfile.mkdtemp(prefix='previous-', dir=STORE))
    for name in FILES:
        shutil.copy2(ROOT / name, backup / name)
    print(f'Previous manifest and lock: {backup}', flush=True)
    with tempfile.TemporaryDirectory(dir=STORE) as tmp:
        for name in FILES:
            (Path(tmp) / name).write_bytes(files[name])
        try:
            for name in reversed(FILES):
                os.replace(Path(tmp) / name, ROOT / name)
            verify_graph(ROOT, pin((ROOT / 'Cargo.toml').read_text()))
        except BaseException:
            for name in FILES:
                shutil.copy2(backup / name, ROOT / name)
            raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['prepare', 'check', 'trial', 'apply', 'restore'])
    parser.add_argument('target', nargs='?', help='full commit SHA, or previous-* directory for restore')
    parser.add_argument('--source', type=Path, default=ROOT.parent / 'metal2vulkan')
    args = parser.parse_args()
    STORE.mkdir(exist_ok=True)
    lock = (STORE / 'intake.lock').open('a')
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    original = {name: (ROOT / name).read_bytes() for name in FILES}
    old = pin(original['Cargo.toml'].decode())
    candidate = original.copy()
    if args.action == 'restore':
        backup = Path(args.target or '').resolve()
        require(backup.parent == STORE and backup.name.startswith('previous-'), 'expected a saved previous-* pair')
        candidate = {name: (backup / name).read_bytes() for name in FILES}
        rev = pin(candidate['Cargo.toml'].decode())
        require(candidate['Cargo.toml'] == original['Cargo.toml'].replace(old.encode(), rev.encode()),
                'manifest has other local edits; compare the backup manually')
    elif args.action in ('trial', 'apply'):
        rev = args.target or ''
        require(re.fullmatch('[0-9a-f]{40}', rev), 'pass a full lowercase 40-character commit SHA')
        candidate['Cargo.toml'] = original['Cargo.toml'].replace(b'.upstream/' + old.encode() + b'/', b'.upstream/' + rev.encode() + b'/')
    else:
        require(not args.target, 'check/prepare use the current manifest')
        rev = old
    print(f'{args.action}: {old} -> {rev}', flush=True)
    if args.action in ('apply', 'restore'):
        verify_tree(STORE / old, old)
        verify_graph(ROOT, old)
    if args.action == 'check':
        verify_tree((STORE / rev).resolve(), rev)
        verify_graph(ROOT, rev)
        return
    prepare(args.source.resolve(), rev)
    if args.action == 'prepare':
        verify_graph(ROOT, rev)
        return
    with tempfile.TemporaryDirectory(prefix='trial-', dir=STORE) as temp:
        trial = Path(temp)
        for name in ('src', 'shaders', 'plugin', 'tools', 'tests'):
            shutil.copytree(ROOT / name, trial / name)
        shutil.copy2(ROOT / 'build.rs', trial)
        for name in FILES:
            (trial / name).write_bytes(candidate[name])
        (trial / '.upstream').mkdir()
        (trial / '.upstream' / rev).symlink_to(STORE / rev, target_is_directory=True)
        if args.action != 'restore':
            metadata(trial, locked=False)
        verify_graph(trial, rev)
        subprocess.run(['bash', 'tools/check.sh'], cwd=trial, check=True,
                       env={**os.environ, 'CARGO_TARGET_DIR': str(ROOT / 'target' / 'trials' / rev)})
        verify_tree(STORE / rev, rev)
        candidate['Cargo.lock'] = (trial / 'Cargo.lock').read_bytes()
        require(all((ROOT / name).read_bytes() == original[name] for name in FILES),
                'manifest or lock changed during trial; nothing applied')
        if args.action != 'trial' and candidate != original:
            publish(candidate)
            print('Applied source pin only; no deployment.')
        else:
            print('Checks passed. Active files unchanged.')


if __name__ == '__main__':
    try:
        main()
    except subprocess.CalledProcessError as exc:
        raise SystemExit(f'{exc.cmd[0]} failed ({exc.returncode}); no candidate published') from None
