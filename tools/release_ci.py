"""The release button's helpers, run by .github/workflows/release.yml on a Windows runner.

  plan [--server-only] [--dry-run]  main's tests are green, the build was raised, the notes are new; picks
                        the tag (a dry run only warns about the build and the notes)
  host                  puts the pinned sixm_host.dll in release-out when its source hasn't changed
  check <tag> <build>   the last look before publishing: every file there, signed, packed and pinned right

Each step stops with a plain reason when something isn't ready. Nothing here uploads anything.
"""
import hashlib, io, json, os, re, subprocess, sys, urllib.request, zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, 'release-out')
TARGET = os.path.join(os.environ.get('CARGO_TARGET_DIR') or os.path.join(ROOT, 'target'), 'release')
NOTES = os.path.join(ROOT, '.github', 'release-notes.md')
REPO = os.environ.get('GITHUB_REPOSITORY', 'traidy2222/sixm')
FILES = ['sixm.dll', 'sixm_host.dll', 'sixm-server.exe', 'sixm-mod-p11.zip', 'sixm-server-p11.zip',
         'sixm-voice-resource.zip', 'SixM-Windows-Launcher.zip', 'update.json', 'update.sig']
# What the host is built from: unchanged since the release that first shipped it means that release's file is reused.
HOST_SOURCES = ['mods/sixm-host', 'crates/solo-gpu', 'crates/solo-hle', 'crates/larp-loader', 'crates/larp-game']


def run(*args):
    return subprocess.run(args, capture_output=True, text=True, encoding='utf-8', cwd=ROOT, check=True).stdout.strip()


def fail(why):
    print(f'::error::{why}')
    sys.exit(1)


def output(name, value):
    print(f'{name}: {value}')
    if os.environ.get('GITHUB_OUTPUT'):
        with open(os.environ['GITHUB_OUTPUT'], 'a', encoding='utf-8') as f:
            f.write(f'{name}={value}\n')


def sha(data):
    return hashlib.sha256(data).hexdigest()


def numbers(text):
    return [int(x) for x in re.findall(r'\d+', text)]


def source_build():
    text = open(os.path.join(ROOT, 'mods/sixm/src/update.rs'), encoding='utf-8').read()
    return int(re.search(r'pub const BUILD: u32 = (\d+)', text)[1])


def plan(server_only, dry):
    stop = (lambda why: print(f'::warning::(dry run) {why}')) if dry else fail
    head = run('git', 'rev-parse', 'HEAD')
    runs = json.loads(run('gh', 'api', f'repos/{REPO}/commits/{head}/check-runs?check_name=test'))['check_runs']
    if not runs or any(r.get('conclusion') != 'success' for r in runs):
        fail("main's `test` check isn't green on this commit (yet). Wait for it, then press the button again.")
    last = json.loads(run('gh', 'release', 'list', '--repo', REPO, '-L', '1', '--json', 'tagName,name'))[0]
    protocol, count = numbers(last['tagName'])[:2]
    tag = f'p{protocol}.{count + 1}'
    old = int(re.search(r'build (\d+)', last['name'])[1])
    build = source_build()
    if server_only and build != old:
        stop(f'"server only" keeps the build number, but the source says {build} and the last release {old}.')
    if not server_only and build <= old:
        stop(f'BUILD in mods/sixm/src/update.rs is still {build} (the last release is build {old}). '
             'Raise it by one in a pull request first, or run with "server only" if only the server changed.')
    notes = open(NOTES, encoding='utf-8').read().strip() if os.path.exists(NOTES) else ''
    if len(notes) < 80:
        stop('Write the release notes in .github/release-notes.md (in a pull request) first.')
    last_notes = run('gh', 'release', 'view', last['tagName'], '--repo', REPO, '--json', 'body', '--jq', '.body')
    if notes == last_notes.strip():
        stop(f'.github/release-notes.md still holds the notes of {last["tagName"]}. Write the new ones first.')
    output('tag', tag)
    output('build', build)
    output('title', f'{tag} (build {build})')
    output('commit', head)


def host():
    source = json.load(open(os.path.join(ROOT, 'apps/sixm-launcher/host-source.json'), encoding='utf-8'))
    pin = open(os.path.join(ROOT, 'apps/sixm-launcher/host.sha256'), encoding='ascii').read().strip()
    changed = subprocess.run(['git', 'diff', '--quiet', source['source_ref'], 'HEAD', '--', *HOST_SOURCES], cwd=ROOT).returncode
    if changed:
        fail(f"The host's source changed since {source['source_ref']}, so this release needs a new sixm_host.dll and a new pin "
             '(apps/sixm-launcher/host.sha256 and host-source.json). The button only reuses a pinned host: '
             'make this release by hand on the maintainer PC.')
    with urllib.request.urlopen(source['asset_url'], timeout=60) as response:
        data = response.read()
    if sha(data) != pin:
        fail(f"The host at {source['asset_url']} isn't the pinned one.")
    os.makedirs(OUT, exist_ok=True)
    open(os.path.join(OUT, 'sixm_host.dll'), 'wb').write(data)
    print(f"host: the pinned one from {source['source_ref']}")


def check(tag, build):
    bad = []

    def ok(name, good, why=''):
        print(('ok    ' if good else 'WRONG ') + name + ('' if good else f': {why}'))
        if not good:
            bad.append(name)

    data = {f: open(os.path.join(OUT, f), 'rb').read() for f in FILES if os.path.exists(os.path.join(OUT, f))}
    ok(f'all {len(FILES)} files are there', len(data) == len(FILES), ', '.join(sorted(set(FILES) - set(data))))
    if bad:
        fail('NOT READY')
    built = lambda name: open(os.path.join(TARGET, name), 'rb').read()
    manifest = json.loads(data['update.json'])
    ok('signed as the build in the source', manifest['build'] == int(build) == source_build(), f"{manifest['build']}, {build}, {source_build()}")
    ok('the signature is for this sixm.dll', manifest['sha256'] == sha(data['sixm.dll']), 'sign again')
    ok('the signature has its length', len(data['update.sig'].strip()) == 128, 'sign again')
    ok('the mod is the one just built', data['sixm.dll'] == built('sixm.dll'))
    ok('the server is the one just built', data['sixm-server.exe'] == built('sixm-server.exe'))
    ok('the menus are inside sixm.dll', built('sixm-nui-host.exe') in data['sixm.dll'], 'build sixm with SIXM_NUI_HOST_EXE')
    pin = open(os.path.join(ROOT, 'apps/sixm-launcher/host.sha256'), encoding='ascii').read().strip()
    ok('the host is the pinned one', sha(data['sixm_host.dll']) == pin)

    def packed(zipname, end):
        z = zipfile.ZipFile(io.BytesIO(data[zipname]))
        return next((z.read(i) for i in z.namelist() if i.endswith(end)), b'')

    ok('mod package holds this sixm.dll', packed('sixm-mod-p11.zip', 'sixm.dll') == data['sixm.dll'])
    ok('mod package holds this host', packed('sixm-mod-p11.zip', 'sixm_host.dll') == data['sixm_host.dll'])
    ok('server package holds this server', packed('sixm-server-p11.zip', 'sixm-server.exe') == data['sixm-server.exe'])
    launcher = zipfile.ZipFile(io.BytesIO(data['SixM-Windows-Launcher.zip']))
    ok('launcher package has the launcher, its .bat and README',
       {'sixm-launcher.exe', 'launcher.bat', 'README.txt'} <= set(launcher.namelist()))
    exe = launcher.read('sixm-launcher.exe') if 'sixm-launcher.exe' in launcher.namelist() else b''
    ok('launcher is the one just built', exe == built('sixm-launcher.exe'))
    ok('launcher carries this host', data['sixm_host.dll'] in exe)
    keys = [f'{f}/{i}' for f in data if f.endswith('.zip') for i in zipfile.ZipFile(io.BytesIO(data[f])).namelist()
            if re.search(r'\.(key|cert|dpapi|log)$|\.env|store\.json$', i)]
    ok('no key, log or saved data packed', not keys, ', '.join(keys))
    sums_path = os.path.join(OUT, 'SHA256SUMS.txt')
    sums = dict(reversed(line.split(' *')) for line in open(sums_path, encoding='ascii').read().splitlines() if ' *' in line) \
        if os.path.exists(sums_path) else {}
    ok('the checksum list is right', sums == {f: sha(b) for f, b in data.items()})
    if bad:
        fail(f'NOT READY: {len(bad)} wrong')
    print(f'PASS: ready to publish as {tag}')


if __name__ == '__main__':
    what = sys.argv[1] if len(sys.argv) > 1 else ''
    if what == 'plan':
        plan('--server-only' in sys.argv, '--dry-run' in sys.argv)
    elif what == 'host':
        host()
    elif what == 'check' and len(sys.argv) == 4:
        check(sys.argv[2], sys.argv[3])
    else:
        sys.exit(__doc__)
