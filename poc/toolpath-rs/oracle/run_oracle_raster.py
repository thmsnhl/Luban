#!/usr/bin/env python3
"""Generate raster oracle cases with synthetic images and record the reference engine's output.
usage: run_oracle_raster.py <path-to-LunarTPP>   (engine is not in the repo; run it only on these synthetic files)
Writes oracle/raster/<name>.png, .case.json (our settings) and .expected.json (engine output)."""
import json, os, random, shutil, struct, subprocess, sys, tempfile, zlib
HERE = os.path.dirname(os.path.abspath(__file__)); OUT = os.path.join(HERE, 'raster')

def png(path, w, h, rgb):
    raw = b''.join(b'\0' + bytes(c for px in rgb[y*w:(y+1)*w] for c in px) for y in range(h))
    ch = lambda t, d: struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d))
    open(path, 'wb').write(b'\x89PNG\r\n\x1a\n' + ch(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 2, 0, 0, 0)) + ch(b'IDAT', zlib.compress(raw)) + ch(b'IEND', b''))

def image(kind, w, h, rnd):
    px = []
    for y in range(h):
        for x in range(w):
            if kind == 'noise': px.append(tuple(rnd.randrange(256) for _ in range(3)))
            elif kind == 'ramp': v = int(255 * x / max(1, w - 1)); px.append((v, v, v))
            elif kind == 'blobs':
                v = int(127 + 120 * __import__('math').sin(x / 3.1) * __import__('math').cos(y / 4.3)); px.append((v, max(0, v - 30), min(255, v + 20)))
            else: v = 0 if ((x // 3 + y // 3) % 2 == 0) else 255; px.append((v, v, v))
    return px

def build(name, kind, sw, sh, wmm, hmm, mode, algo='Atkinson', grey='Luma', invert=False, thr=168, seed=0):
    return dict(name=name, kind=kind, sw=sw, sh=sh, w=wmm, h=hmm, mode=mode, algo=algo, grey=grey, invert=invert, thr=thr, seed=seed)

CASES = [
    build('bw_noise_small', 'noise', 12, 9, 1.682, 1.262, 'bw', seed=1),
    build('bw_noise_down', 'noise', 120, 80, 6.0, 4.0, 'bw', seed=2),
    build('bw_blobs_up', 'blobs', 30, 20, 9.0, 6.0, 'bw', seed=3),
    build('bw_thr_100_luster', 'blobs', 40, 40, 5.0, 5.0, 'bw', grey='Luster', thr=100),
    build('bw_invert_luminance', 'ramp', 50, 10, 7.0, 3.0, 'bw', grey='Luminance', invert=True),
    build('bw_check', 'check', 24, 24, 4.2, 4.2, 'bw'),
    build('grey_atkinson_ramp', 'ramp', 40, 10, 5.6, 1.4, 'greyscale'),
    build('grey_fs_blobs', 'blobs', 60, 40, 8.0, 5.0, 'greyscale', algo='FloydSteinburg'),
    build('grey_stucki_noise', 'noise', 30, 30, 4.2, 4.2, 'greyscale', algo='Stucki', seed=4),
    build('grey_burkes_down', 'blobs', 200, 100, 7.0, 3.5, 'greyscale', algo='Burkes'),
    build('grey_jjn_up', 'blobs', 20, 20, 6.0, 6.0, 'greyscale', algo='JarvisJudiceNinke'),
    build('grey_sierra2', 'ramp', 33, 17, 5.0, 2.5, 'greyscale', algo='Sierra2'),
    build('grey_sierra3_lum', 'blobs', 31, 29, 4.0, 4.0, 'greyscale', algo='Sierra3', grey='Luminance'),
    build('grey_sierralite_inv', 'noise', 25, 25, 3.5, 3.5, 'greyscale', algo='SierraLite', invert=True, seed=5),
    # added after the rules were fixed: first run of these was a blind check
    build('blind_bw_wide', 'noise', 77, 13, 10.0, 1.9, 'bw', grey='Luminance', thr=90, seed=21),
    build('blind_bw_tall_up', 'blobs', 9, 40, 2.0, 12.0, 'bw', thr=200, seed=22),
    build('blind_grey_stucki_down', 'blobs', 300, 150, 9.5, 4.7, 'greyscale', algo='Stucki', seed=23),
    build('blind_grey_sierralite_mixed', 'noise', 18, 90, 6.3, 3.1, 'greyscale', algo='SierraLite', grey='Luster', seed=24),
    build('blind_grey_atkinson_inv', 'ramp', 64, 64, 8.0, 8.0, 'greyscale', algo='Atkinson', invert=True, grey='Luminance'),
    build('blind_grey_jjn_check', 'check', 45, 30, 7.7, 5.1, 'greyscale', algo='JarvisJudiceNinke'),
]

def main():
    engine = os.path.abspath(sys.argv[1]); os.makedirs(OUT, exist_ok=True)
    for c in CASES:
        rnd = random.Random(c['seed']); p = f"{OUT}/{c['name']}"
        png(p + '.png', c['sw'], c['sh'], image(c['kind'], c['sw'], c['sh'], rnd))
        json.dump({k: c[k] for k in ('w', 'h', 'mode', 'algo', 'grey', 'invert', 'thr')} | {'fillInterval': 0.14, 'work': 2500, 'jog': 2500, 'power': 60},
                  open(p + '.case.json', 'w'), indent=1)
        wd = tempfile.mkdtemp(); shutil.copy(p + '.png', f'{wd}/img.png')
        gc = {"direction": "Horizontal", "movementMode": "greyscale-line", "fillInterval": 0.14, "fillDensity": 1/0.14, "stepOver": 0.14, "pathType": "fill", "jogSpeed": 2500, "workSpeed": 2500,
              "plungeSpeed": 800, "dwellTime": 5, "fixedPowerEnabled": True, "fixedPower": 60, "multiPassEnabled": True, "multiPasses": 1, "initialHeightOffset": 0, "multiPassDepth": 1,
              "constantPowerMode": False, "auxiliaryAirPump": 0, "halfDiodeMode": False, "optimizePath": False}
        tr = {"positionX": 0, "positionY": 0, "positionZ": 0, "rotationX": 0, "rotationY": 0, "rotationZ": 0, "scaleX": 1, "scaleY": 1, "scaleZ": 1, "width": c['w'], "height": c['h'], "flipX": 0, "flipY": 0}
        cf = {"greyscaleAlgorithm": c['grey'], "algorithm": c['algo'], "invert": c['invert'], "bwThreshold": c['thr'], "contrast": 50, "brightness": 50, "whiteClip": 255}
        d = {"headType": "laser", "type": "image", "toolPathLength": 1, "data": [{"visible": True, "modelID": "m1", "headType": "laser", "sourceType": "raster", "mode": c['mode'],
             "sourceHeight": c['sh'], "sourceWidth": c['sw'], "originalName": "img.png", "uploadName": "img.png", "processImageName": "img.png", "transformation": tr, "config": cf,
             "type": "image", "useLegacyEngine": False, "gcodeConfig": gc, "toolParams": {}, "materials": {"diameter": 0, "isRotate": False}, "toolpathFileName": "out.json",
             "identifier": "Snapmaker 2.0 A350", "laserPointOnMode": "switch_mode"}]}
        json.dump(d, open(f'{wd}/settings.json', 'w'))
        subprocess.run([engine, 'slicelaser', '-v', '-p', '-j', 'settings.json', '-l', '.', '-o', '.'], cwd=wd, capture_output=True, timeout=120, env={'PATH': '/usr/bin'})
        shutil.copy(f'{wd}/out.json', p + '.expected.json'); shutil.rmtree(wd)
        print('ok', c['name'])
main()
