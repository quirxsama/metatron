#!/usr/bin/env python3
"""Metatron 3.0 deterministic plan validator and task-state helper (Python 3.9+)."""
import argparse
import json
import os
import re
import sys
import tempfile
from pathlib import Path, PurePosixPath

ROLES = {'SCOUT', 'VISIONARY', 'ARCHITECT', 'FORGE', 'ORACLE', 'SENTINEL'}
ARCHANGELS = {'SCOUT': 'URIEL', 'VISIONARY': 'JOPHIEL', 'ARCHITECT': 'RAZIEL', 'FORGE': 'MICHAEL', 'ORACLE': 'GABRIEL', 'SENTINEL': 'RAPHAEL'}
READ_ONLY = {'SCOUT', 'ORACLE', 'SENTINEL'}
LIMITS = {'Lite': (1, 1), 'Standard': (4, 12), 'Orchestra': (10, 40)}
ACTIVE = {'running', 'reported'}
ID = re.compile(r'^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$')


def require(condition, message):
    if not condition:
        raise ValueError(message)


def strings(value, label):
    require(isinstance(value, list) and all(isinstance(x, str) and x.strip() for x in value), f'{label}: expected list of nonblank strings')
    require(len(set(value)) == len(value), f'{label}: duplicates')
    return value


def scope(path):
    require(isinstance(path, str) and path and not any(c in path for c in '\\*?[]\x00\n\r'), f'invalid scope {path!r}')
    p = PurePosixPath(path)
    require(not p.is_absolute() and '..' not in p.parts and path == str(p), f'noncanonical or unsafe scope {path!r}')
    return p.parts


def overlaps(a, b):
    x, y = scope(a), scope(b)
    n = min(len(x), len(y))
    return x[:n] == y[:n]


def conflict(a, b):
    return any(overlaps(x, y) for x in a['writes'] for y in b['writes'] + b['reads']) or any(overlaps(x, y) for x in b['writes'] for y in a['reads'])


def validate(plan):
    require(isinstance(plan, dict), 'plan must be an object')
    mode = plan.get('mode')
    require(isinstance(mode, str) and mode in LIMITS, 'invalid mode')
    for key, maximum in zip(('max_parallel', 'max_dispatches'), LIMITS[mode]):
        n = plan.get(key)
        require(type(n) is int and 1 <= n <= maximum, f'{key}: expected 1..{maximum}')
    tasks = plan.get('tasks')
    require(isinstance(tasks, list) and tasks, 'tasks must be nonempty list')
    require(len(tasks) <= plan['max_dispatches'], 'task count exceeds dispatch budget')
    by_id = {}
    for t in tasks:
        require(isinstance(t, dict), 'task must be object')
        ident = t.get('id')
        require(isinstance(ident, str) and ID.fullmatch(ident), 'invalid task id')
        require(ident not in by_id, f'duplicate task {ident}')
        by_id[ident] = t
        role = t.get('role')
        require(isinstance(role, str) and role in ROLES, f'{ident}: invalid role')
        require(t.get('archangel') == ARCHANGELS[role], f'{ident}: archangel must be {ARCHANGELS[role]} for role {role}')
        require(isinstance(t.get('goal'), str) and t['goal'].strip(), f'{ident}: missing goal')
        for key in ('depends_on', 'reads', 'writes', 'checks', 'skills'):
            strings(t.get(key), f'{ident}.{key}')
        require(t['checks'], f'{ident}: missing acceptance checks')
        for p in t['reads'] + t['writes']:
            scope(p)
        require(role not in READ_ONLY or not t['writes'], f'{ident}: read-only role declares writes')
        if role in {'VISIONARY', 'ARCHITECT'}:
            require(all(p.endswith('.md') for p in t['writes']), f'{ident}: planning roles may only write explicit Markdown documents')
    for ident, t in by_id.items():
        require(all(d in by_id and d != ident for d in t['depends_on']), f'{ident}: unknown/self dependency')
    remaining = set(by_id)
    visited = set()
    while remaining:
        layer = {i for i in remaining if set(by_id[i]['depends_on']) <= visited}
        require(layer, 'dependency cycle detected')
        visited |= layer
        remaining -= layer
    return by_id


def new_state(plan):
    by_id = validate(plan)
    return {'version': 1, 'plan': plan, 'dispatches': 0, 'tasks': {i: {'status': 'pending', 'attempts': 0, 'history': []} for i in by_id}}


def validate_state(s):
    require(isinstance(s, dict) and s.get('version') == 1, 'unsupported state')
    by_id = validate(s['plan'])
    require(set(s['tasks']) == set(by_id), 'state/plan task mismatch')
    for i, item in s['tasks'].items():
        require(item['status'] in {'pending', 'running', 'reported', 'verified', 'failed'}, f'{i}: invalid state')
        require(type(item['attempts']) is int and 0 <= item['attempts'] <= 3, f'{i}: invalid attempt count')
        require(isinstance(item['history'], list), f'{i}: invalid history')
    require(type(s['dispatches']) is int and s['dispatches'] == sum(x['attempts'] for x in s['tasks'].values()) <= s['plan']['max_dispatches'], 'invalid dispatch accounting')
    return by_id


def ready(s):
    by_id = validate_state(s)
    active = [by_id[i] for i, x in s['tasks'].items() if x['status'] in ACTIVE]
    slots = min(s['plan']['max_parallel'] - len(active), s['plan']['max_dispatches'] - s['dispatches'])
    if slots <= 0:
        return []
    # Longest successor path: iterative, not recursive.
    depth = {}
    while len(depth) < len(by_id):
        for i in reversed(list(by_id)):
            if i in depth:
                continue
            children = [j for j, t in by_id.items() if i in t['depends_on']]
            if all(j in depth for j in children):
                depth[i] = 1 + max((depth[j] for j in children), default=0)
    candidates = sorted(by_id, key=lambda i: -depth[i])
    result = []
    for i in candidates:
        t, x = by_id[i], s['tasks'][i]
        if x['status'] != 'pending' or x['attempts'] >= 3:
            continue
        if not all(s['tasks'][d]['status'] == 'verified' for d in t['depends_on']):
            continue
        if any(conflict(t, a) for a in active):
            continue
        result.append(i)
        active.append(t)
        if len(result) == slots:
            break
    return result


def transition(s, action, ident, detail=None):
    by_id = validate_state(s)
    require(ident in by_id, f'unknown task {ident}')
    x = s['tasks'][ident]
    old = x['status']
    if action == 'start':
        require(ident in ready(s), f'{ident}: task not in next ready batch')
        require(detail and detail.strip(), 'actual backend handle required')
        require(not any(y.get('handle') == detail and y['status'] in ACTIVE for y in s['tasks'].values()), 'active handle already assigned')
        x['status'] = 'running'
        x['handle'] = detail
        x['attempts'] += 1
        s['dispatches'] += 1
    elif action == 'report':
        require(old == 'running' and detail and detail.strip(), 'report requires running task and evidence')
        x['status'] = 'reported'
    elif action == 'verify':
        require(old == 'reported' and detail and detail.strip(), 'verify requires reported task and evidence')
        x['status'] = 'verified'
    elif action == 'fail':
        require(old in ACTIVE and detail and detail.strip(), 'fail requires active task and reason')
        x['status'] = 'failed'
    elif action == 'retry':
        require(old == 'failed' and x['attempts'] < 3, 'retry requires failed task with fewer than 3 attempts')
        require(s['dispatches'] < s['plan']['max_dispatches'], 'dispatch budget exhausted')
        x['status'] = 'pending'
        x.pop('handle', None)
    else:
        raise ValueError('unknown transition')
    x['history'].append({'action': action, 'detail': detail, 'attempt': x['attempts']})
    return s


def status(s):
    by_id = validate_state(s)
    failed = {i for i, x in s['tasks'].items() if x['status'] == 'failed'}
    blocked = set(failed)
    while True:
        newer = blocked | {i for i, t in by_id.items() if set(t['depends_on']) & blocked}
        if newer == blocked:
            break
        blocked = newer
    return {'dispatches': s['dispatches'], 'remaining_dispatches': s['plan']['max_dispatches'] - s['dispatches'], 'ready': ready(s), 'blocked_by_failure': [i for i in by_id if i in blocked - failed and s['tasks'][i]['status'] == 'pending'], 'budget_exhausted': s['dispatches'] >= s['plan']['max_dispatches'], 'all_verified': all(x['status'] == 'verified' for x in s['tasks'].values()), 'tasks': {i: {k: v for k, v in x.items() if k != 'history'} for i, x in s['tasks'].items()}}


def read_json(path):
    return json.loads(Path(path).read_text(encoding='utf-8'))


def save(path, data, create=False):
    path = Path(path)
    payload = json.dumps(data, indent=2, ensure_ascii=False) + '\n'
    if create:
        with path.open('x', encoding='utf-8') as f:
            f.write(payload)
        return
    fd, tmp = tempfile.mkstemp(prefix='.metatron-', dir=path.parent)
    try:
        with os.fdopen(fd, 'w', encoding='utf-8') as f:
            f.write(payload)
        os.replace(tmp, path)
    finally:
        if os.path.exists(tmp):
            os.unlink(tmp)


def inventory(roots):
    # Best-effort metadata reader, deliberately not a full YAML parser. Never execute skill bodies.
    result = []
    for root in roots:
        for p in sorted(Path(root).expanduser().glob('*/SKILL.md')):
            try:
                with p.open(encoding='utf-8', errors='replace') as f:
                    if f.readline().strip() != '---':
                        continue
                    lines = []
                    for line in f:
                        if line.strip() == '---':
                            break
                        lines.append(line.rstrip('\n'))
                        if len(lines) > 200:
                            raise ValueError('frontmatter too long')
                    else:
                        continue
                fields = {}
                for j, line in enumerate(lines):
                    match = re.match(r'^(name|description):\s*(.*)$', line)
                    if not match:
                        continue
                    key, value = match.groups()
                    following = []
                    for item in lines[j+1:]:
                        if item and not item[0].isspace():
                            break
                        following.append(item.strip())
                    if value.startswith(('>', '|')):
                        value = ' '.join(following)
                    elif following:
                        value = ' '.join([value] + following)
                    fields[key] = value.strip().strip('\"\'')
                if fields.get('name') and fields.get('description'):
                    result.append({'name': fields['name'], 'description': fields['description'][:1200], 'path': str(p)})
            except (OSError, ValueError):
                continue
    return result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest='action', required=True)
    sub.add_parser('roles', help='list the six role and Archangel mappings')
    for name in ('validate', 'init'):
        q = sub.add_parser(name)
        q.add_argument('plan')
        if name == 'init':
            q.add_argument('state')
    for name in ('ready', 'status', 'start', 'report', 'verify', 'fail', 'retry'):
        q = sub.add_parser(name)
        q.add_argument('state')
        if name not in ('ready', 'status'):
            q.add_argument('task')
        flag = {'start': '--handle', 'report': '--evidence', 'verify': '--evidence', 'fail': '--reason'}.get(name)
        if flag:
            q.add_argument(flag, required=True, dest='detail')
    q = sub.add_parser('inventory')
    q.add_argument('roots', nargs='*')
    q.add_argument('--query', default='')
    a = p.parse_args()
    try:
        if a.action == 'roles':
            policies = {'SCOUT': 'none', 'VISIONARY': 'assigned_markdown_only', 'ARCHITECT': 'assigned_markdown_only', 'FORGE': 'assigned_paths_only', 'ORACLE': 'none', 'SENTINEL': 'none'}
            result = [{'role': role, 'archangel': ARCHANGELS[role], 'write_policy': policies[role]} for role in ('SCOUT', 'VISIONARY', 'ARCHITECT', 'FORGE', 'ORACLE', 'SENTINEL')]
        elif a.action == 'inventory':
            rows = inventory(a.roots or ['~/.agents/skills', '~/.config/opencode/skills', '.agents/skills', '.opencode/skills'])
            words = set(re.findall(r'\w+', a.query.lower()))
            if words:
                rows = sorted(rows, key=lambda r: -len(words & set(re.findall(r'\w+', (r['name'] + ' ' + r['description']).lower()))))
                rows = [r for r in rows if words & set(re.findall(r'\w+', (r['name'] + ' ' + r['description']).lower()))]
            result = rows
        elif a.action == 'validate':
            result = {'valid': True, 'tasks': list(validate(read_json(a.plan)))}
        elif a.action == 'init':
            s = new_state(read_json(a.plan))
            save(a.state, s, create=True)
            result = status(s)
        else:
            s = read_json(a.state)
            if a.action == 'ready':
                result = ready(s)
            elif a.action == 'status':
                result = status(s)
            else:
                transition(s, a.action, a.task, getattr(a, 'detail', None))
                save(a.state, s)
                result = status(s)
        print(json.dumps(result, indent=2, ensure_ascii=False))
    except (ValueError, OSError, KeyError, TypeError, AttributeError) as e:
        print(f'metatron: {e}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
