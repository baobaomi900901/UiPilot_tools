"""Replay the proposed evidence retirement rules; no runtime implementation is exercised."""
import json
from pathlib import Path

cases = json.loads(Path(__file__).with_name('lifecycle-cases.json').read_text())['cases']

def replay(events):
    phase, gen, seq, mask, selection = 'retired', 0, 0, None, 'none'
    for event in events:
        op, g, *args = event
        if op == 'begin':
            assert phase in ('retired', 'manual_only') and g > gen
            phase, gen, seq, mask, selection = 'capturing', g, 0, None, 'none'
        elif g != gen:
            continue
        elif op == 'frame' and phase == 'capturing':
            phase = 'mask_pending'
        elif op == 'mask_ok' and phase == 'mask_pending':
            mask, phase = args[0], 'ready'
        elif op in ('mask_fail', 'mask_lost', 'mask_replaced', 'close', 'layout_lost', 'screen_permission_lost', 'frame_lost'):
            phase, mask, selection, seq = 'retired', None, 'none', seq + 1
        elif op == 'invalidate_auto' and phase == 'ready':
            phase, selection, seq = 'manual_only', 'none', seq + 1
        elif op == 'ax_invalidate' and phase == 'ready':
            selection, seq = 'none', seq + 1
        elif op == 'request' and phase == 'ready':
            assert args[0] > seq
            seq, selection = args[0], 'none'
        elif op == 'publish' and phase == 'ready' and args == [seq, mask] and mask is not None:
            selection = 'green'
        elif op == 'manual_drag' and phase in ('ready', 'manual_only') and mask is not None:
            x, y, w, h = args
            # The fixture captures [0,100) and [120,220) across y=[0,100).
            if w > 0 and h > 0 and 0 <= y and y+h <= 100 and ((0 <= x and x+w <= 100) or (120 <= x and x+w <= 220)):
                selection = 'manual'
        elif op == 'expect':
            assert selection == args[0], (event, selection)
        elif op == 'expect_retired':
            assert phase == 'retired' and mask is None and selection == 'none'
    return {'phase': phase, 'generation': gen, 'selection': selection}

for case in cases:
    actual = replay(case['events'])
    assert actual == case['expected'], (case['id'], actual, case['expected'])
    print(case['id'], actual['phase'], actual['selection'])
print(f"PASS {len(cases)} lifecycle scenarios")
