"""Conservative synthetic oracle, not a CG implementation or native verification."""
import json
from pathlib import Path

D = json.loads(Path(__file__).with_name('cg-cases.json').read_text())
W, displays = D['windows'], D['displays']

def overlap(a, b):
    return a[0] < b[0]+b[2] and b[0] < a[0]+a[2] and a[1] < b[1]+b[3] and b[1] < a[1]+a[3]

def contains(r, p):
    return r[0] <= p[0] < r[0]+r[2] and r[1] <= p[1] < r[1]+r[3]

def captured(r):
    xs = sorted({r[0], r[0]+r[2]} | {x for d in displays for x in (d[0], d[0]+d[2]) if r[0] < x < r[0]+r[2]})
    ys = sorted({r[1], r[1]+r[3]} | {y for d in displays for y in (d[1], d[1]+d[3]) if r[1] < y < r[1]+r[3]})
    return all(any(contains(d, ((a+b)/2, (c+e)/2)) for d in displays) for a,b in zip(xs,xs[1:]) for c,e in zip(ys,ys[1:]))

def decide(c):
    if not c.get('complete', True) or not (c['B'] == c['A'] == c['P']):
        return 'manual_only'
    if c.get('stale_sequence'):
        return 'free'
    target = W[c['target']]; ordered = c['A']; p = c['point']
    if not any(contains(d, p) for d in displays): return 'free'
    front = [n for n in ordered if W[n]['onscreen'] and W[n]['alpha'] > 0 and contains(W[n]['rect'],p)]
    if not front or front[0] != c['target']: return 'free'
    ahead = [W[n] for n in ordered[:ordered.index(c['target'])] if W[n]['onscreen'] and W[n]['alpha'] > 0]
    def visible(r): return captured(r) and not any(overlap(r, w['rect']) for w in ahead)
    competitors = [n for n in ordered if W[n]['pid'] == target['pid'] and W[n]['layer'] == 0 and W[n]['rect'] == target['rect']]
    if len(competitors) == 1 and not c.get('excluded_count', 0) and visible(c['candidate']): return 'green'
    return 'white' if visible(target['rect']) else 'free'

for case in D['cases']:
    actual = decide(case)
    assert actual == case['expected'], (case['id'], actual, case['expected'])
    print(case['id'], actual)
print(f"PASS {len(D['cases'])} synthetic CG scenarios")

# Extend C10 only for the identity thought experiment. The two worlds have
# different ground truth but expose the same AX directory and script/CG row.
c10 = next(c for c in D['cases'] if c['id'] == '10')
bounds = tuple(W[c10['target']]['rect'])
cg_id = 41
fixture_backing_for_ax = {'W': 'viewer-backing', 'S': 'root-backing'}
worlds = ({cg_id: 'viewer-backing'}, {cg_id: 'root-backing'})

def visible_observations(backing_for_cg, script_class):
    # Grant the exact script ID -> CGWindowID join in both worlds.
    rows = tuple((window_id, script_class, 1, bounds) for window_id in backing_for_cg)
    ax_directory = (('W', bounds), ('S', 'excluded'))
    return rows, ax_directory

for script_class in ('brow', 'dktw'):
    a, b = (visible_observations(world, script_class) for world in worlds)
    assert a == b and decide(c10) == 'white'

# Independent fixture records bind each side to a backing object. Neither
# record belongs to the Finder observations nor goes into the publication gate.
matches_w = [world[cg_id] == fixture_backing_for_ax['W'] for world in worlds]
assert matches_w == [True, False]
print('PASS C10 scripting observations coincide for both classes; independent fixture ownership distinguishes A/B')
