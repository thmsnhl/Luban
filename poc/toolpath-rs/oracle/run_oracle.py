#!/usr/bin/env python3
"""Run the reference LunarTPP engine on the SVG cases in ./cases and store its toolpath JSON.

The engine binary is NOT part of this repository. Pass its path (e.g. the Linux build from
the npm package @snapmaker/snapmaker-lunar). Cases are our own test files.
Usage: run_oracle.py /path/to/LunarTPP [case-name ...]
"""
import json, os, re, subprocess, sys, tempfile, shutil

HERE = os.path.dirname(os.path.abspath(__file__))

def camel(s):
    p = s.split('_'); return p[0] + ''.join(x.title() for x in p[1:])

def build_settings(case, svg_name):
    gc = {"optimizePath": False, "movementMode": "greyscale-line", "pathType": "path", "fillInterval": 0.14,
          "fillDensity": 1/0.14, "stepOver": 0.14, "jogSpeed": 3000, "workSpeed": 800, "plungeSpeed": 800,
          "dwellTime": 5, "fixedPowerEnabled": True, "fixedPower": 100, "multiPassEnabled": True,
          "multiPasses": 1, "initialHeightOffset": 0, "multiPassDepth": 1, "constantPowerMode": False,
          "auxiliaryAirPump": 0, "halfDiodeMode": False}
    gc.update(case.get("gcodeConfig", {}))
    tr = {"positionX": 0, "positionY": 0, "positionZ": 0, "rotationX": 0, "rotationY": 0, "rotationZ": 0,
          "scaleX": 1, "scaleY": 1, "scaleZ": 1, "width": case["width"], "height": case["height"], "flipX": 0, "flipY": 0}
    tr.update(case.get("transformation", {}))
    return {"headType": "laser", "type": "vector", "toolPathLength": 1, "data": [{
        "visible": True, "modelID": "m1", "headType": "laser", "sourceType": "svg", "mode": "vector",
        "sourceHeight": case["height"], "sourceWidth": case["width"], "originalName": svg_name,
        "uploadName": svg_name, "processImageName": svg_name, "transformation": tr,
        "config": {"greyscaleAlgorithm": "Luma", "algorithm": "Atkinson", "stroke-width": "0.25"},
        "type": "vector", "useLegacyEngine": False, "gcodeConfig": gc, "toolParams": {},
        "materials": {"diameter": 0, "isRotate": False}, "toolpathFileName": "out.json",
        "identifier": "Snapmaker 2.0 A350", "laserPointOnMode": "switch_mode"}]}

def main():
    engine = os.path.abspath(sys.argv[1]); only = set(sys.argv[2:])
    for meta in sorted(f for f in os.listdir(os.path.join(HERE, 'cases')) if f.endswith('.case.json')):
        name = meta[:-len('.case.json')]
        if only and name not in only: continue
        case = json.load(open(os.path.join(HERE, 'cases', meta)))
        work = tempfile.mkdtemp(prefix='oracle-')
        try:
            svg_name = name + '_parsed.svg'
            shutil.copy(os.path.join(HERE, 'cases', name + '.svg'), os.path.join(work, svg_name))
            json.dump(build_settings(case, svg_name), open(os.path.join(work, 'settings.json'), 'w'))
            r = subprocess.run([engine, 'slicelaser', '-v', '-p', '-j', 'settings.json', '-l', '.', '-o', '.'],
                               cwd=work, capture_output=True, text=True, timeout=120, env={'PATH': '/usr/bin'})
            if 'Success' not in r.stdout + r.stderr:
                print(name, 'FAILED:', (r.stdout + r.stderr)[-300:]); continue
            shutil.copy(os.path.join(work, 'out.json'), os.path.join(HERE, 'cases', name + '.expected.json'))
            print(name, 'ok')
        finally:
            shutil.rmtree(work, ignore_errors=True)

main()
