"""Cross-review upstream D05; the final check is a count-before-error regression.
Run with the upstream test Python and pass the absolute mac_acc repository path.
"""
import copy
import json
import sys
from pathlib import Path

repo = Path(sys.argv[1]).resolve()
sys.path[:0] = [str(repo / 'scripts'), str(repo / 'docs/provider/g0-candidate-2')]
from validate_draft import ROOT, parse, validate, validate_exchange
from jsonschema import ValidationError

examples = {e['case_id']: e['value'] for e in parse((ROOT / 'examples.json').read_bytes())['examples']}
source = copy.deepcopy(examples['W03']['result']['app'])
def wire(v):
    return parse(json.dumps(v, ensure_ascii=False, separators=(',', ':')).encode('utf-8'))
def rejects(fn):
    try: fn()
    except (ValueError, UnicodeError, ValidationError, AssertionError): return
    raise AssertionError('expected rejection')

w, d, p, r = [wire(examples[k]) for k in ('W02', 'W03', 'W05', 'W06')]
validate_exchange(w, d, p, r, source_app=source)
err = wire(examples['E00']); err['id'] = p['id']
validate_exchange(w, d, p, wire(err), source_app=source)
for field in ('request_tag', 'app'):
    bad = copy.deepcopy(r)
    if field == 'app': bad['result']['app']['launch_id'] = 'wrong-launch'
    else: bad['result'][field] = 'wrong-tag'
    rejects(lambda: validate_exchange(w, d, p, wire(bad), source_app=source))
raw = json.dumps(w, separators=(',', ':')).encode()
assert b'"generation":1' in raw
for token in (b'1.0', b'1e0', b'true', b'9007199254740992'):
    mutated = raw.replace(b'"generation":1', b'"generation":'+token, 1)
    rejects(lambda: validate(parse(mutated), 'windows_request', directory=ROOT))
for bad in (b'\xff', b'{"a":1,"a":2}', b'{"a":NaN}'):
    rejects(lambda: parse(bad))
print('PASS serialized positive and error chains, identity/tag mismatch and lexical negatives')
# Available directory must be rejected independently before any later probe error.
bad = copy.deepcopy(d); bad['result']['raw_count'] += 1
validate(bad, 'windows_response', directory=ROOT)  # schema alone cannot check count arithmetic
rejects(lambda: validate_exchange(w, wire(bad), p, wire(err), source_app=source))
print('PASS exchange rejects inconsistent directory before probe error')
