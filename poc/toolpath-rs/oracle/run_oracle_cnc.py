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
    return C
def main():
    engine = os.path.abspath(sys.argv[1]); os.makedirs(OUT, exist_ok=True)
    for name, s, w, h, gc in cases():
        p = f'{OUT}/{name}'; open(p + '.svg', 'w').write(s)
        g = dict(GC); g.update(gc); json.dump({'width': w, 'height': h, 'gcode': g}, open(p + '.case.json', 'w'), indent=1)
        wd = tempfile.mkdtemp(); shutil.copy(p + '.svg', f'{wd}/a.svg')
        T = {"positionX": 0, "positionY": 0, "positionZ": 0, "rotationX": 0, "rotationY": 0, "rotationZ": 0, "scaleX": 1, "scaleY": 1, "scaleZ": 1, "width": w, "height": h, "flipX": 0, "flipY": 0}
        d = {"headType": "cnc", "type": "vector", "toolPathLength": 1, "data": [{"visible": True, "modelID": "m1", "headType": "cnc", "sourceType": "svg", "mode": "vector",
             "sourceHeight": h, "sourceWidth": w, "originalName": "a.svg", "uploadName": "a.svg", "processImageName": "a.svg", "transformation": T, "config": {"stroke-width": "0.25"},
             "type": "vector", "useLegacyEngine": False, "gcodeConfig": g, "toolParams": {"toolDiameter": 3.175, "toolAngle": 180, "toolShaftDiameter": 3.175, "toolType": "endMill"},
             "materials": {"diameter": 0, "isRotate": False}, "toolpathFileName": "out.json", "identifier": "Snapmaker 2.0 A350"}]}
        json.dump(d, open(f'{wd}/settings.json', 'w'))
        subprocess.run([engine, 'slicecnc', '-v', '-p', '-j', 'settings.json', '-l', '.', '-o', '.'], cwd=wd, capture_output=True, timeout=120, env={'PATH': '/usr/bin'})
        shutil.copy(f'{wd}/out.json', p + '.expected.json'); shutil.rmtree(wd); print('ok', name)
main()
