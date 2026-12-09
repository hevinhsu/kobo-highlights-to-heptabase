#!/usr/bin/env python3
"""Isolated CLI contract fixture; never accesses the real Heptabase app."""
import json, pathlib, sys
root = pathlib.Path(__file__).parent
state_path = root / 'remote.json'
args = sys.argv[1:]
if args == ['--version']:
    if (root / 'fail-version').exists():
        sys.exit(1)
    version_path = root / 'cli-version'
    print(version_path.read_text().strip() if version_path.exists() else '0.8.0')
    sys.exit(0)
state = json.loads(state_path.read_text()) if state_path.exists() else {'creates': 0, 'saves': 0, 'revision': 0}
def persist():
    state_path.write_text(json.dumps(state))
def option(name):
    return args[args.index(name) + 1]
def fail(message):
    print(json.dumps({'error': message}))
    sys.exit(1)
def fault(name):
    p = root / name
    if p.exists():
        p.unlink()
        fail(name)
def annotate(node):
    if node.get('type') not in ('text', 'doc', 'hard_break'):
        node.setdefault('attrs', {}).setdefault('id', 'node-' + str(id(node)))
    for child in node.get('content', []):
        annotate(child)
if args[:2] == ['card', 'list']:
    print(json.dumps({'results': [], 'total': 0}))
elif args[:2] == ['note', 'create']:
    marker = pathlib.Path(option('--content-file')).read_text().splitlines()[2]
    state.update(id='11111111-1111-4111-8111-111111111111', title='Kobo highlights', content={'type': 'doc', 'content': [
        {'type': 'heading', 'attrs': {'level': 1}, 'content': [{'type': 'text', 'text': 'Kobo highlights'}]},
        {'type': 'paragraph', 'content': [{'type': 'text', 'text': marker}]}]})
    state['creates'] += 1
    state['revision'] += 1
    state['contentMd5'] = str(state['revision'])
    persist()
    fault('fail-create-after-commit')
    print(json.dumps({'id': state['id'], 'title': state['title']}))
elif args[:2] == ['note', 'read']:
    fault('fail-read')
    if args[2] != state.get('id'):
        fail('missing card')
    result = {k: state[k] for k in ['id', 'title', 'content', 'contentMd5']}
    result['content'] = json.dumps(result['content'])
    print(json.dumps(result))
elif args[:2] == ['note', 'save']:
    if option('--content-md5') != state['contentMd5']:
        fail('conflict')
    state['content'] = json.loads(pathlib.Path(option('--content-file')).read_text())
    annotate(state['content'])
    state['title'] = state['content']['content'][0]['content'][0]['text']
    state['saves'] += 1
    state['revision'] += 1
    state['contentMd5'] = str(state['revision'])
    persist()
    fault('fail-save-after-commit')
    print(json.dumps({'id': state['id'], 'status': 'success'}))
else:
    fail('unsupported mock command')
