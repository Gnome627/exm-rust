#!/usr/bin/env python3
"""Пакет ассетов Source-режима (`src/source/`): модели MDL v37 + VTX v6 и текстуры VTF 7.0 из папки игры HL2 → `source.pack`.

    python tools/source_pack.py <папка hl2> source.pack

Пакет в репозиторий не входит (ассеты Valve): `build.rs` вшивает его в exe, если он лежит в корне или задан
`EXM_SOURCE_PACK`. Формат — `src/source/pack.rs`. Оси и единицы остаются Source (дюймы, X вперёд, Z вверх): перевод — в
движке. Анимации разбираются кадрами по `CalcBonePosition`/`CalcBoneQuaternion` (`game_shared/bone_setup.cpp`).
"""
import math
import os
import struct
import sys

MODELS = [
    ('player', 'models/PLAYER.MDL'),
    ('v_crowbar', 'models/Weapons/v_crowbar.mdl'),
    ('w_crowbar', 'models/Weapons/w_crowbar.mdl'),
    ('v_physcannon', 'models/Weapons/v_physcannon.mdl'),
    ('w_physics', 'models/Weapons/w_physics.mdl'),
]

# Звуки (`scripts/sounds.txt`, `game_sounds_weapons.txt`): шаги по поверхностям, монтировка.
SOUNDS = ['player/footsteps/%s%d.wav' % (s, k) for s in ('dirt', 'concrete', 'metal') for k in range(1, 5)] + [
    'weapons/iceaxe/iceaxe_swing1.wav', 'weapons/crowbar/crowbar_impact1.wav', 'weapons/crowbar/crowbar_impact2.wav',
] + ['impact/bullets/flesh/flesh%d.wav' % k for k in range(1, 4)] + [
    'weapons/physcannon/%s.wav' % n for n in ('hold_loop', 'physcannon_charge', 'physcannon_claws_close',
    'physcannon_claws_open', 'physcannon_decline', 'physcannon_drop', 'physcannon_dryfire', 'physcannon_dryfire2',
    'physcannon_launch', 'physcannon_pickup')] + ['player/pl_fallpain1.wav', 'player/pl_fallpain3.wav', 'common/wpn_select.wav', 'common/wpn_moveselect.wav', 'common/wpn_denyselect.wav']

# Интерфейс (`scripts/weapon_*.txt`, `TextureData`): значки оружия в выборе (`w_icons*`, с `b` — выбранное) и прицелы;
# шрифты чисел схемы (`ClientScheme.res`, `HudNumbers`: DIN-Light, DIN-Regular).
SPRITES = ['Sprites/w_icons1', 'Sprites/w_icons1b', 'Sprites/w_icons2', 'Sprites/w_icons2b', 'Sprites/crosshairs']
FILES = ['resource/DINLi.ttf', 'resource/DINRg.ttf']

# Секвенции с чужой модели того же скелета `Bip01`: у Семпера беты приседа нет, берётся присед Conscript.
# Своего приседа у Семпера беты нет: стоя — присед солдата Combine, на ходу — его ходьба вприсядку; руки — из своей
# `Idle01` (у солдата они держат автомат, а у Семпера монтировка).
ARMS = ('Clavicle', 'UpperArm', 'Forearm', 'Hand', 'Finger')
BORROW = {'player': [('models/Combine_Soldier.mdl', 'CrouchIdle', 'crouch_idle', 'ACT_CROUCHIDLE'),
                     ('models/Combine_Soldier.mdl', 'Crouch_WalkALL', 'crouch_walk', 'ACT_WALK_CROUCH')]}


def find_ci(root, rel):
    """Путь без учёта регистра (данные HL2 — с Windows)."""
    cur = root
    for part in rel.replace('\\', '/').split('/'):
        if not part:
            continue
        low = part.lower()
        hit = next((n for n in os.listdir(cur) if n.lower() == low), None) if os.path.isdir(cur) else None
        if hit is None:
            return None
        cur = os.path.join(cur, hit)
    return cur


class Buf:
    def __init__(self, d):
        self.d = d

    def i(self, o):
        return struct.unpack_from('<i', self.d, o)[0]

    def h(self, o):
        return struct.unpack_from('<h', self.d, o)[0]

    def H(self, o):
        return struct.unpack_from('<H', self.d, o)[0]

    def B(self, o):
        return self.d[o]

    def f(self, o, n=1):
        v = struct.unpack_from('<%df' % n, self.d, o)
        return v[0] if n == 1 else list(v)

    def s(self, o):
        return self.d[o:self.d.index(b'\0', o)].decode('latin1')


def angle_quat(x, y, z):
    sr, cr = math.sin(x / 2), math.cos(x / 2)
    sp, cp = math.sin(y / 2), math.cos(y / 2)
    sy, cy = math.sin(z / 2), math.cos(z / 2)
    return [sr * cp * cy - cr * sp * sy, cr * sp * cy + sr * cp * sy, cr * cp * sy - sr * sp * cy, cr * cp * cy + sr * sp * sy]


def anim_value(b, at, frame):
    """Значение RLE-потока на целом кадре (s = 0 в `CalcBone*`)."""
    k = frame
    valid, total = b.B(at), b.B(at + 1)
    if total < valid:
        k = 0
    while total <= k:
        k -= total
        at += (valid + 1) * 2
        valid, total = b.B(at), b.B(at + 1)
        if total < valid:
            k = 0
    if valid > k:
        return b.h(at + (k + 1) * 2)
    return b.h(at + valid * 2)


# --- VTF ---------------------------------------------------------------------------------------------------------------

def c565(c):
    return ((c >> 11) & 31) * 255 // 31, ((c >> 5) & 63) * 255 // 63, (c & 31) * 255 // 31


def dxt_colors(b, o, alpha1):
    c0, c1 = struct.unpack_from('<HH', b, o)
    p0, p1 = c565(c0), c565(c1)
    if c0 > c1 or not alpha1:
        p2 = tuple((2 * a + c) // 3 for a, c in zip(p0, p1))
        p3 = tuple((a + 2 * c) // 3 for a, c in zip(p0, p1))
        return [p0 + (255,), p1 + (255,), p2 + (255,), p3 + (255,)]
    p2 = tuple((a + c) // 2 for a, c in zip(p0, p1))
    return [p0 + (255,), p1 + (255,), p2 + (255,), (0, 0, 0, 0)]


def decode(fmt, w, h, data):
    out = bytearray(w * h * 4)
    if fmt in (0, 12):  # RGBA8888, BGRA8888
        for p in range(w * h):
            r, g, bb, a = data[p * 4:p * 4 + 4]
            out[p * 4:p * 4 + 4] = bytes((bb, g, r, a) if fmt == 12 else (r, g, bb, a))
        return bytes(out)
    if fmt in (2, 3):  # RGB888, BGR888
        for p in range(w * h):
            r, g, bb = data[p * 3:p * 3 + 3]
            out[p * 4:p * 4 + 4] = bytes((bb, g, r, 255) if fmt == 3 else (r, g, bb, 255))
        return bytes(out)
    block = 8 if fmt == 13 else 16
    bw, bh = max(1, (w + 3) // 4), max(1, (h + 3) // 4)
    for by in range(bh):
        for bx in range(bw):
            o = (by * bw + bx) * block
            alpha = None
            if fmt == 14:
                bits = int.from_bytes(data[o:o + 8], 'little')
                alpha = [((bits >> (4 * i)) & 15) * 17 for i in range(16)]
                o += 8
            elif fmt == 15:
                a0, a1 = data[o], data[o + 1]
                bits = int.from_bytes(data[o + 2:o + 8], 'little')
                if a0 > a1:
                    tab = [a0, a1] + [((7 - i) * a0 + i * a1) // 7 for i in range(1, 7)]
                else:
                    tab = [a0, a1] + [((5 - i) * a0 + i * a1) // 5 for i in range(1, 5)] + [0, 255]
                alpha = [tab[(bits >> (3 * i)) & 7] for i in range(16)]
                o += 8
            cols = dxt_colors(data, o, fmt == 13)
            idx = struct.unpack_from('<I', data, o + 4)[0]
            for i in range(16):
                x, y = bx * 4 + i % 4, by * 4 + i // 4
                if x >= w or y >= h:
                    continue
                c = cols[(idx >> (2 * i)) & 3]
                if alpha is not None:
                    c = c[:3] + (alpha[i],)
                out[(y * w + x) * 4:(y * w + x) * 4 + 4] = bytes(c)
    return bytes(out)


def mip_size(fmt, w, h):
    if fmt == 13:
        return max(1, (w + 3) // 4) * max(1, (h + 3) // 4) * 8
    if fmt in (14, 15):
        return max(1, (w + 3) // 4) * max(1, (h + 3) // 4) * 16
    if fmt in (2, 3):
        return w * h * 3
    return w * h * 4


def load_vtf(path):
    d = open(path, 'rb').read()
    assert d[:4] == b'VTF\0', path
    header = struct.unpack_from('<I', d, 12)[0]
    w, h = struct.unpack_from('<HH', d, 16)
    frames = struct.unpack_from('<H', d, 24)[0]
    fmt = struct.unpack_from('<I', d, 0x34)[0]
    mips = d[0x38]
    low = struct.unpack_from('<I', d, 0x39)[0]
    lw, lh = d[0x3D], d[0x3E]
    o = header
    if low != 0xFFFFFFFF and lw and lh:
        o += mip_size(low, lw, lh)
    # мипы от мелкого к крупному, у каждого — все кадры; крупный — последним
    for m in range(mips - 1, 0, -1):
        o += mip_size(fmt, max(1, w >> m), max(1, h >> m)) * frames
    if fmt not in (0, 2, 3, 12, 13, 14, 15):
        raise ValueError('%s: формат VTF %d' % (path, fmt))
    return w, h, decode(fmt, w, h, d[o:o + mip_size(fmt, w, h)])


def base_texture(root, cd, name):
    """Материал `VertexLitGeneric`: `$basetexture` из vmt (если есть, иначе vtf под тем же именем), `$bumpmap` и
    отражение `$envmap` с маской в альфе карты нормалей (`$normalmapalphaenvmapmask`) — блеск монтировки."""
    vmt = find_ci(root, 'materials/%s%s.vmt' % (cd, name))
    tex, keys = cd + name, {}
    if vmt:
        for line in open(vmt, 'rb').read().decode('latin1').splitlines():
            if line.strip().startswith('//'):
                continue
            parts = [p for p in line.replace('\t', ' ').split('"') if p.strip()]
            if len(parts) >= 2:
                keys[parts[0].strip().lower()] = parts[1].strip()
    tex = keys.get('$basetexture', tex)
    base = find_ci(root, 'materials/%s.vtf' % tex)
    if base is None:
        return None
    bump = find_ci(root, 'materials/%s.vtf' % keys['$bumpmap']) if '$bumpmap' in keys else None
    env = '$envmap' in keys and keys.get('$normalmapalphaenvmapmask', '0') != '0' and bump is not None
    return {'base': base, 'bump': bump, 'env': env}


# --- MDL ---------------------------------------------------------------------------------------------------------------

def load_model(root, rel):
    path = find_ci(root, rel)
    b = Buf(open(path, 'rb').read())
    assert b.d[:4] == b'IDST' and b.i(4) == 37, rel
    nb, bi = b.i(156), b.i(160)
    bones = []
    for k in range(nb):
        o = bi + k * 196
        bones.append({
            'name': b.s(o + b.i(o)), 'parent': b.i(o + 4), 'value': b.f(o + 32, 6), 'scale': b.f(o + 56, 6),
            'pose_to_bone': b.f(o + 80, 12), 'quat': b.f(o + 164, 4),
        })
    # текстуры и семейство скинов 0
    texs = [b.s(b.i(228) + k * 32 + b.i(b.i(228) + k * 32)) for k in range(b.i(224))]
    cds = [b.s(b.i(b.i(236) + 4 * k)) for k in range(b.i(232))]
    nref, skin = b.i(240), b.i(248)
    skin0 = [b.h(skin + 2 * k) for k in range(nref)]
    tex_files = []
    for t in texs:
        hit = None
        for cd in cds:
            hit = base_texture(root, cd.replace('\\', '/'), t)
            if hit:
                break
        tex_files.append(hit)
    # секвенции → первая анимация смеси
    seqs = []
    ag = b.i(192)
    for s in range(b.i(204)):
        o = b.i(208) + s * 188
        label = b.s(o + b.i(o))
        act = b.s(o + b.i(o + 4)) if b.i(o + 4) else ''
        flags = b.i(o + 8)
        blend = b.H(o + b.i(o + 56))
        anim_index = b.i(ag + 8 * blend + 4)
        a = b.i(184) + anim_index * 92
        fps, frames, anim_at = b.f(a + 4), b.i(a + 12), a + b.i(a + 48)
        keys = []
        for fr in range(frames):
            for k, bone in enumerate(bones):
                pa = anim_at + k * 32
                fl = b.i(pa)
                if fl & 1:
                    pos = [bone['value'][j] + (anim_value(b, pa + b.i(pa + 4 + 4 * j), fr) * bone['scale'][j] if b.i(pa + 4 + 4 * j) else 0.0) for j in range(3)]
                else:
                    pos = b.f(pa + 4, 3)
                if fl & 2:
                    ang = [bone['value'][3 + j] + (anim_value(b, pa + b.i(pa + 16 + 4 * j), fr) * bone['scale'][3 + j] if b.i(pa + 16 + 4 * j) else 0.0) for j in range(3)]
                    q = angle_quat(*ang)
                else:
                    q = b.f(pa + 16, 4)
                keys.append(pos + q)
        seqs.append({'name': label, 'act': act, 'loop': bool(flags & 1), 'fps': fps, 'frames': frames, 'keys': keys})
    # меши: часть 0 каждой группы тел, LOD 0 из VTX
    vtx_path = find_ci(root, rel[:-4] + '.dx80.vtx')
    v = Buf(open(vtx_path, 'rb').read())
    assert v.i(0) == 6, vtx_path
    meshes = []
    for bp in range(b.i(252)):
        bo = b.i(256) + bp * 16
        if b.i(bo + 4) == 0:
            continue
        mo = bo + b.i(bo + 12)  # модель 0
        vbp = v.i(32) + bp * 8
        vmo = vbp + v.i(vbp + 4)
        vlod = vmo + v.i(vmo + 4)
        for m in range(b.i(mo + 72)):
            me = mo + b.i(mo + 76) + m * 68
            mat, nverts, voff = b.i(me), b.i(me + 8), b.i(me + 12)
            base = mo + b.i(mo + 84) + voff * 64
            vm = vlod + v.i(vlod + 4) + m * 9
            verts, idx, remap = [], [], {}
            for g in range(v.i(vm)):
                sg = vm + v.i(vm + 4) + g * 25
                sv, si = sg + v.i(sg + 4), sg + v.i(sg + 12)
                sgi = [v.H(si + 2 * k) for k in range(v.i(sg + 8))]

                def vert(n):
                    orig = v.h(sv + n * 15 + 12)
                    if orig not in remap:
                        o = base + orig * 64
                        w = b.f(o, 4)
                        bn = [b.h(o + 16 + 2 * k) for k in range(4)]
                        cnt = b.h(o + 24)
                        bn = [bn[k] if k < cnt else 0 for k in range(4)]
                        w = [w[k] if k < cnt else 0.0 for k in range(4)]
                        remap[orig] = len(verts)
                        verts.append((b.f(o + 32, 3), b.f(o + 44, 3), b.f(o + 56, 2), bn, w))
                    return remap[orig]
                for st in range(v.i(sg + 16)):
                    so = sg + v.i(sg + 20) + st * 27
                    n, at, fl = v.i(so), v.i(so + 4), v.B(so + 18)
                    ids = sgi[at:at + n]
                    if fl & 2:
                        for k in range(n - 2):
                            t = (ids[k], ids[k + 1], ids[k + 2]) if k % 2 == 0 else (ids[k + 1], ids[k], ids[k + 2])
                            if len(set(t)) == 3:
                                idx += [vert(x) for x in t]
                    else:
                        idx += [vert(x) for x in ids]
            assert nverts >= len(verts)
            meshes.append({'texture': skin0[mat] if mat < len(skin0) else mat, 'verts': verts, 'indices': idx})
    return {'bones': bones, 'meshes': meshes, 'seqs': seqs, 'tex_files': tex_files, 'texs': texs}


def qmul(a, b):
    ax, ay, az, aw = a
    bx, by, bz, bw = b
    return [aw * bx + ax * bw + ay * bz - az * by, aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw, aw * bw - ax * bx - ay * by - az * bz]


def qconj(a):
    return [-a[0], -a[1], -a[2], a[3]]


def world_rots(bones, local):
    out = []
    for k, bone in enumerate(bones):
        out.append(qmul(out[bone['parent']], local[k]) if bone['parent'] >= 0 else local[k])
    return out


def bone_key(name):
    """Имя кости без различий скелетов: `ValveBiped.Bip01_L_Thigh` (горожане, солдаты) и `Bip01 L Thigh` (Семпер,
    Conscript) — одно; у ValveBiped верх спины `Spine4`, шея `Neck1`, голова `Head1`."""
    n = name.replace('ValveBiped.', '').replace('_', ' ').lower()
    return {'bip01 spine4': 'bip01 spine3', 'bip01 neck1': 'bip01 neck', 'bip01 head1': 'bip01 head'}.get(n, n)


def qrot(q, v):
    return qmul(qmul(q, list(v) + [0.0]), qconj(q))[:3]


def retarget(dst, src, seq, keep=None):
    """Секвенция `src` на скелет `dst` по именам костей: поворот кости в модели относительно покоя переносится как
    есть (у Conscript бёдра — дети `Spine`, у Семпера — `Pelvis`), длины костей остаются свои, а смещение корня
    исходной модели (у ValveBiped корень — таз) переносится на корень Семпера. `keep` — кадр своей секвенции
    Семпера: кости, которых нет в `src` или чьи имена в `keep['bones']`, берут его локальные повороты."""
    by_name = {bone_key(b['name']): k for k, b in enumerate(src['bones'])}
    rest_d = [angle_quat(*b['value'][3:]) for b in dst['bones']]
    rest_s = [angle_quat(*b['value'][3:]) for b in src['bones']]
    wd, ws = world_rots(dst['bones'], rest_d), world_rots(src['bones'], rest_s)
    ns, nd = len(src['bones']), len(dst['bones'])
    s_root = next(k for k, b in enumerate(src['bones']) if b['parent'] < 0)
    own = keep['keys'][:nd] if keep else [list(b['value'][:3]) + rest_d[k] for k, b in enumerate(dst['bones'])]
    kept = set(keep['bones']) if keep else set()
    match = []
    for b in dst['bones']:
        j = by_name.get(bone_key(b['name']))
        match.append(None if j is None or any(x in b['name'] for x in kept) else j)
    keys = []
    for fr in range(seq['frames']):
        fk = seq['keys'][fr * ns:(fr + 1) * ns]
        wa = world_rots(src['bones'], [k[3:] for k in fk])
        world = []
        for k, b in enumerate(dst['bones']):
            j = match[k]
            if j is None:
                world.append(qmul(world[b['parent']], own[k][3:]) if b['parent'] >= 0 else own[k][3:])
            else:
                world.append(qmul(qmul(wa[j], qconj(ws[j])), wd[k]))
        shift = [fk[s_root][i] - src['bones'][s_root]['value'][i] for i in range(3)]
        for k, b in enumerate(dst['bones']):
            q = qmul(qconj(world[b['parent']]), world[k]) if b['parent'] >= 0 else world[k]
            pos = list(b['value'][:3])
            if b['parent'] < 0:
                pos = [pos[i] + shift[i] for i in range(3)]
            keys.append(pos + q)
    return keys


# --- запись ------------------------------------------------------------------------------------------------------------

def wstr(out, s):
    e = s.encode('utf-8')
    out += struct.pack('<H', len(e)) + e


def main():
    root, dest = sys.argv[1], sys.argv[2]
    textures, tex_ids = [], {}
    models = []
    for name, rel in MODELS:
        m = load_model(root, rel)
        for src_rel, src_seq, label, act in BORROW.get(name, []):
            src = load_model(root, src_rel)
            seq = next(x for x in src['seqs'] if x['name'] == src_seq)
            keep = {'keys': next(x for x in m['seqs'] if x['name'].lower() == 'idle01')['keys'], 'bones': ARMS}
            m['seqs'].append({'name': label, 'act': act, 'loop': True, 'fps': seq['fps'], 'frames': seq['frames'],
                              'keys': retarget(m, src, seq, keep)})
        def tex_id(f, alpha):
            key = os.path.relpath(f, root).lower()
            if key not in tex_ids:
                w, h, rgba = load_vtf(f)
                tex_ids[key] = len(textures)
                textures.append((key, w, h, rgba, alpha))
            return tex_ids[key]

        # Материал меша: основная текстура, карта нормалей (альфа — маска отражения) и есть ли отражение.
        local = []
        for t, f in zip(m['texs'], m['tex_files']):
            if f is None:
                print('нет текстуры', t)
                local.append((0xFFFF, 0xFFFF, 0))
                continue
            bump = tex_id(f['bump'], 1) if f['bump'] else 0xFFFF
            local.append((tex_id(f['base'], 0), bump, int(f['env'])))
        models.append((name, m, local))
        print('%s: костей %d, мешей %d (%d треугольников), секвенций %d' % (
            name, len(m['bones']), len(m['meshes']), sum(len(x['indices']) for x in m['meshes']) // 3, len(m['seqs'])))
    out = bytearray(b'EXSP') + struct.pack('<I', 4)
    out += struct.pack('<I', len(textures))
    for key, w, h, rgba, alpha in textures:
        wstr(out, key)
        out += struct.pack('<IIB', w, h, alpha) + rgba
    out += struct.pack('<I', len(models))
    for name, m, local in models:
        wstr(out, name)
        out += struct.pack('<I', len(m['bones']))
        for bone in m['bones']:
            wstr(out, bone['name'])
            out += struct.pack('<i', bone['parent']) + struct.pack('<12f', *bone['pose_to_bone'])
            # покой: поза кости из value
            out += struct.pack('<7f', *(bone['value'][:3] + angle_quat(*bone['value'][3:])))
        out += struct.pack('<I', len(m['meshes']))
        for mesh in m['meshes']:
            t = mesh['texture']
            out += struct.pack('<HHB', *(local[t] if t < len(local) else (0xFFFF, 0xFFFF, 0)))
            out += struct.pack('<I', len(mesh['verts']))
            for pos, nrm, uv, bn, w in mesh['verts']:
                out += struct.pack('<8f', *(list(pos) + list(nrm) + list(uv))) + struct.pack('<4B', *[max(0, x) for x in bn]) + struct.pack('<4f', *w)
            out += struct.pack('<I', len(mesh['indices'])) + struct.pack('<%dH' % len(mesh['indices']), *mesh['indices'])
        out += struct.pack('<I', len(m['seqs']))
        for s in m['seqs']:
            wstr(out, s['name'])
            wstr(out, s['act'])
            out += struct.pack('<BfI', s['loop'], s['fps'], s['frames'])
            for k in s['keys']:
                out += struct.pack('<7f', *k)
    out += struct.pack('<I', len(SOUNDS))
    for rel in SOUNDS:
        wav = open(find_ci(root, 'sound/' + rel), 'rb').read()
        wstr(out, rel)
        out += struct.pack('<I', len(wav)) + wav
    out += struct.pack('<I', len(SPRITES))
    for rel in SPRITES:
        w, h, rgba = load_vtf(find_ci(root, 'materials/' + rel + '.vtf'))
        wstr(out, rel.split('/')[-1].lower())
        out += struct.pack('<II', w, h) + rgba
    out += struct.pack('<I', len(FILES))
    for rel in FILES:
        data = open(find_ci(root, rel), 'rb').read()
        wstr(out, rel.split('/')[-1])
        out += struct.pack('<I', len(data)) + data
    open(dest, 'wb').write(out)
    print('%s: %d КБ, текстур %d' % (dest, len(out) // 1024, len(textures)))


if __name__ == '__main__':
    main()
