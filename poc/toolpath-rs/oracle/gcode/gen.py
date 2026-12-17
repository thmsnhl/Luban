#!/usr/bin/env python3
"""Build oracle/gcode/manifest.json and run Luban's REAL GcodeGenerator.js (from this repository) on our toolpath JSON
to record the reference G-code text. usage: gen.py <luban-repo-root>. Needs node. Writes oracle/gcode/expected/*.nc|cnc."""
import glob, json, os, subprocess, sys
HERE = os.path.dirname(os.path.abspath(__file__)); ROOT = os.path.abspath(sys.argv[1]); OR = os.path.dirname(HERE)
os.makedirs(f'{HERE}/expected', exist_ok=True)
LASER = {"jogSpeed": 3000, "workSpeed": 800, "plungeSpeed": 800, "dwellTime": 5, "fixedPowerEnabled": True, "fixedPower": 100, "multiPassEnabled": True,
         "multiPasses": 1, "initialHeightOffset": 0, "multiPassDepth": 1, "pathType": "path", "movementMode": "greyscale-line"}
items = []
def add(name, src, head, cfg, **kw):
    d = dict(name=name, input=src, headType=head, gcodeConfig=cfg, toolHead='LASER_10000mW' if head == 'laser' else 'standardCNCToolheadForSM2', series='Snapmaker 2.0 A350',
             size={'x': 320, 'y': 350}, origin='center', flavor='marlin', positionX=0, positionY=0, rotationB=0, thumbnail='data:image/png;base64,AAAA'); d.update(kw); items.append(d)
for f in sorted(glob.glob(f'{OR}/cases/*.expected.json'))[:8]:
    n = os.path.basename(f)[:-14]; add('lv_' + n, f'cases/{n}.expected.json', 'laser', dict(LASER))
add('lv_multipass3', 'cases/square.expected.json', 'laser', dict(LASER, multiPasses=3, multiPassDepth=0.5, initialHeightOffset=1.5))
add('lv_offset', 'cases/square.expected.json', 'laser', dict(LASER, initialHeightOffset=2, multiPassEnabled=False), positionX=12.345, positionY=-3.2)
add('lv_grbl', 'cases/two_passes.expected.json', 'laser', dict(LASER, multiPasses=2), flavor='grbl')
for f in sorted(glob.glob(f'{OR}/raster/*.expected.json'))[:6]:
    n = os.path.basename(f)[:-14]; add('rs_' + n, f'raster/{n}.expected.json', 'laser', dict(LASER, workSpeed=2500, jogSpeed=2500, fixedPower=60, fixedPowerEnabled=True))
add('rs_nofixed', 'raster/bw_check.expected.json', 'laser', dict(LASER, fixedPowerEnabled=False, workSpeed=2500, jogSpeed=2500), positionX=-7.777, positionY=1.005)
for f in sorted(glob.glob(f'{OR}/cnc/*.expected.json')):
    n = os.path.basename(f)[:-14]; c = json.load(open(f'{OR}/cnc/{n}.case.json'))['gcode']
    add('cnc_' + n, f'cnc/{n}.expected.json', 'cnc', c, positionX=(5.555 if n.endswith('01') else 0), positionY=(-2.125 if n.endswith('01') else 0))
json.dump(items, open(f'{HERE}/manifest.json', 'w'), indent=1)
subprocess.run(['node', f'{HERE}/run_luban.mjs', ROOT, HERE, OR], check=True)
print(len(items), 'cases')
