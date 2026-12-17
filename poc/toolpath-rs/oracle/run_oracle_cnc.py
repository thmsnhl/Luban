#!/usr/bin/env python3
"""Generate CNC (path mode) oracle cases and record the reference engine's output.
usage: run_oracle_cnc.py <path-to-LunarTPP>. Cases are our own synthetic SVGs; the engine is not in the repo."""
import json, os, shutil, subprocess, sys, tempfile, random
HERE = os.path.dirname(os.path.abspath(__file__)); OUT = os.path.join(HERE, 'cnc')
GC = {"optimizePath": False, "pathType": "path", "stepOver": 0.25, "targetDepth": 2.0, "stepDown": 0.5, "safetyHeight": 1, "stopHeight": 80, "enableTab": False,
      "tabWidth": 2, "tabHeight": 1, "tabSpace": 24, "anchor": "Center", "jogSpeed": 1500, "workSpeed": 300, "plungeSpeed": 300, "dwellTime": 5}
def svg(paths, w, h):
    return f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">' + ''.join(f'<path d="{d}" fill="none" stroke="black"/>' for d in paths) + '</svg>'
def poly(rnd, n, w, h, closed):
    pts = [(round(rnd.uniform(1, w - 1), 1), round(rnd.uniform(1, h - 1), 1)) for _ in range(n)]
    return 'M' + ' L'.join(f'{x} {y}' for x, y in pts) + (' Z' if closed else '')
def cases():
    r = random.Random(3); C = []
    C.append(('square', svg(['M5 5 L15 5 L15 15 L5 15 Z'], 20, 20), 20, 20, {}))
    C.append(('depth_clip', svg(['M5 5 L15 5 L15 15 Z'], 20, 20), 20, 20, {'targetDepth': 1.2, 'stepDown': 0.5}))
    C.append(('step_gt_depth', svg(['M5 5 L15 5 L15 15 Z'], 20, 20), 20, 20, {'targetDepth': 1, 'stepDown': 3}))
    C.append(('open_multi', svg(['M2 2 L10 2 L10 10', 'M30 25 L35 25 L35 28', 'M12 20 L20 20'], 40, 30), 40, 30, {'targetDepth': 1, 'stepDown': 0.5}))
    C.append(('feeds', svg(['M2 2 L10 2 L10 10', 'M30 25 L35 25'], 40, 30), 40, 30, {'targetDepth': 1, 'stepDown': 0.5, 'jogSpeed': 2000, 'plungeSpeed': 100, 'workSpeed': 600}))
    C.append(('safety_stop', svg(['M5 5 L15 5'], 20, 20), 20, 20, {'targetDepth': 0.5, 'safetyHeight': 3, 'stopHeight': 50}))
    C.append(('order_file', svg(['M80 10 L84 10 L84 14 Z', 'M10 10 L14 10 L14 14 Z', 'M40 10 L44 10 L44 14 Z'], 100, 30), 100, 30, {'targetDepth': 0.5}))
    C.append(('scaled', svg(['M0 0 L100 0 L100 50 L0 50 Z', 'M20 20 L80 30'], 100, 50), 50, 25, {'targetDepth': 0.75, 'stepDown': 0.25}))
    for i in range(8):
        w, h = r.choice([(40, 30), (60, 60), (25, 80)])
        ps = [poly(r, r.randint(3, 6), w, h, r.random() < 0.5) for _ in range(r.randint(1, 4))]
        C.append((f'rand_{i:02d}', svg(ps, w, h), w * r.choice([1, 1, 2]) / 1, h, {'targetDepth': round(r.uniform(0.4, 3), 1), 'stepDown': round(r.choice([0.25, 0.5, 1, 0.7]), 2),
                  'safetyHeight': r.choice([1, 2, 5]), 'workSpeed': r.choice([300, 450, 900]), 'plungeSpeed': r.choice([150, 300]), 'jogSpeed': r.choice([1500, 3000])}))
    r = random.Random(99)  # added after the rules were fixed: first run was a blind check
    for i in range(8):
        w, h = r.choice([(50, 35), (30, 30), (80, 20)])
        ps = [poly(r, r.randint(2, 7), w, h, r.random() < 0.5) for _ in range(r.randint(1, 5))]
        C.append((f'blind_{i:02d}', svg(ps, w, h), w * r.choice([0.5, 1, 1.5]), h * r.choice([1, 0.8]), {'targetDepth': round(r.uniform(0.3, 4), 1), 'stepDown': r.choice([0.2, 0.5, 0.8, 1.5]),
                  'safetyHeight': r.choice([0.5, 1, 4]), 'stopHeight': r.choice([80, 60]), 'workSpeed': r.choice([200, 600, 1200]), 'plungeSpeed': r.choice([100, 300, 600]), 'jogSpeed': r.choice([1000, 2500])}))
    O = lambda **k: dict({'pathType': 'outline', 'targetDepth': 1, 'stepDown': 0.5}, **k)
    C.append(('out_square', svg(['M5 5 L15 5 L15 15 L5 15 Z'], 20, 20), 20, 20, O()))
    C.append(('out_tri_cw', svg(['M10 10 L30 10 L20 30 Z'], 40, 40), 40, 40, O()))
    C.append(('out_tri_ccw', svg(['M10 10 L20 30 L30 10 Z'], 40, 40), 40, 40, O()))
    C.append(('out_open', svg(['M10 10 L30 10 L30 30'], 40, 40), 40, 40, O()))
    C.append(('out_two_apart', svg(['M5 5 L15 5 L15 15 Z', 'M25 25 L35 25 L35 35 L25 35 Z'], 40, 40), 40, 40, O()))
    C.append(('out_overlap', svg(['M5 5 L20 5 L20 20 L5 20 Z', 'M15 15 L30 15 L30 30 L15 30 Z'], 40, 40), 40, 40, O()))
    C.append(('out_nested', svg(['M2 2 L38 2 L38 38 L2 38 Z', 'M12 12 L28 12 L28 28 L12 28 Z'], 40, 40), 40, 40, O()))
    C.append(('out_concave', svg(['M5 5 L35 5 L35 12 L15 12 L15 20 L35 20 L35 35 L5 35 Z'], 40, 40), 40, 40, O()))
    C.append(('out_tool2', svg(['M10 10 L30 10 L20 30 Z'], 40, 40), 40, 40, O(toolDiameter=2)))
    C.append(('out_tool6', svg(['M10 10 L30 10 L20 30 Z'], 40, 40), 40, 40, O(toolDiameter=6)))
    P = lambda **k: dict({'pathType': 'pocket', 'targetDepth': 1, 'stepDown': 0.5, 'stepOver': 1}, **k)
    C.append(('pk_square', svg(['M15 15 L25 15 L25 25 L15 25 Z'], 40, 40), 40, 40, P()))
    C.append(('pk_square_so03', svg(['M15 15 L25 15 L25 25 L15 25 Z'], 40, 37), 40, 37, P(stepOver=0.3)))
    C.append(('pk_tri', svg(['M10 10 L30 10 L20 30 Z'], 40, 40), 40, 40, P(stepOver=2)))
    C.append(('pk_concave', svg(['M5 5 L35 5 L35 12 L15 12 L15 20 L35 20 L35 35 L5 35 Z'], 40, 40), 40, 40, P(stepOver=2)))
    C.append(('pk_u_shape', svg(['M5 5 L35 5 L35 35 L27 35 L27 15 L13 15 L13 35 L5 35 Z'], 40, 40), 40, 40, P(stepOver=1.5)))
    C.append(('pk_nested', svg(['M2 2 L38 2 L38 38 L2 38 Z M12 12 L28 12 L28 28 L12 28 Z'], 40, 40), 40, 40, P(stepOver=2)))
    C.append(('pk_two_apart', svg(['M5 5 L15 5 L15 15 L5 15 Z', 'M25 25 L35 25 L35 35 L25 35 Z'], 40, 40), 40, 40, P(stepOver=1)))
    C.append(('pk_overlap', svg(['M5 5 L20 5 L20 20 L5 20 Z', 'M15 15 L30 15 L30 30 L15 30 Z'], 40, 40), 40, 40, P(stepOver=1)))
    C.append(('pk_tool2', svg(['M10 10 L30 10 L20 30 Z'], 40, 40), 40, 40, P(stepOver=0.7, toolDiameter=2)))
    C.append(('pk_open_only', svg(['M10 10 L30 10 L30 30'], 40, 40), 40, 40, P()))
    import math
    rb = random.Random(2024)  # added after the outline/pocket rules were fixed: first run was a blind check
    for i in range(10):
        n = rb.randint(3, 7); cx, cy, rad = rb.uniform(14, 26), rb.uniform(14, 26), rb.uniform(6, 12); rot = rb.uniform(0, 6.28)
        pts = [(round(cx + rad * math.cos(rot + 2 * math.pi * k / n), 2), round(cy + rad * math.sin(rot + 2 * math.pi * k / n), 2)) for k in range(n)]
        d = 'M' + ' L'.join(f'{x} {y}' for x, y in pts) + ' Z'
        kind = 'outline' if i % 2 == 0 else 'pocket'
        C.append((f'blind_{kind}_{i:02d}', svg([d], 40, 40), 40, 40, {'pathType': kind, 'targetDepth': rb.choice([0.5, 1, 1.5]), 'stepDown': 0.5, 'stepOver': rb.choice([0.4, 0.75, 1.3]),
                  'toolDiameter': rb.choice([1.5, 3.175, 4, 6])}))
    return C
def main():
    engine = os.path.abspath(sys.argv[1]); os.makedirs(OUT, exist_ok=True)
    for name, s, w, h, gc in cases():
        tool = gc.pop('toolDiameter', 3.175)
        p = f'{OUT}/{name}'; open(p + '.svg', 'w').write(s)
        g = dict(GC); g.update(gc); json.dump({'width': w, 'height': h, 'gcode': g, 'toolDiameter': tool}, open(p + '.case.json', 'w'), indent=1)
        wd = tempfile.mkdtemp(); shutil.copy(p + '.svg', f'{wd}/a.svg')
        T = {"positionX": 0, "positionY": 0, "positionZ": 0, "rotationX": 0, "rotationY": 0, "rotationZ": 0, "scaleX": 1, "scaleY": 1, "scaleZ": 1, "width": w, "height": h, "flipX": 0, "flipY": 0}
        d = {"headType": "cnc", "type": "vector", "toolPathLength": 1, "data": [{"visible": True, "modelID": "m1", "headType": "cnc", "sourceType": "svg", "mode": "vector",
             "sourceHeight": h, "sourceWidth": w, "originalName": "a.svg", "uploadName": "a.svg", "processImageName": "a.svg", "transformation": T, "config": {"stroke-width": "0.25"},
             "type": "vector", "useLegacyEngine": False, "gcodeConfig": g, "toolParams": {"toolDiameter": tool, "toolAngle": 180, "toolShaftDiameter": 3.175, "toolType": "endMill"},
             "materials": {"diameter": 0, "isRotate": False}, "toolpathFileName": "out.json", "identifier": "Snapmaker 2.0 A350"}]}
        json.dump(d, open(f'{wd}/settings.json', 'w'))
        subprocess.run([engine, 'slicecnc', '-v', '-p', '-j', 'settings.json', '-l', '.', '-o', '.'], cwd=wd, capture_output=True, timeout=120, env={'PATH': '/usr/bin'})
        shutil.copy(f'{wd}/out.json', p + '.expected.json'); shutil.rmtree(wd); print('ok', name)
main()
