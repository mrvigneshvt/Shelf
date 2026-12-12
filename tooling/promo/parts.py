import math
from pathlib import Path

import bmesh
import bpy
from mathutils import Vector


ROOT = Path(__file__).resolve().parent
OUT = ROOT / "out"
FONTS = {
    "bold": "/usr/share/fonts/noto/NotoSerifDisplay-SemiBold.ttf",
    "regular": "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "symbols": "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
}


def srgb(code):
    values = [int(code[index:index + 2], 16) / 255 for index in (1, 3, 5)]
    linear = [v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4 for v in values]
    return (*linear, 1)


CHAMPAGNE = srgb("#CDB79E")
TERRACOTTA = srgb("#B4533A")
BLACK = (0.004, 0.004, 0.005, 1)
GOLD = (1.0, 0.62, 0.16, 1)
CREAM = (0.93, 0.85, 0.66, 1)
INK = srgb("#2B2420")


def ease(value):
    value = min(max(value, 0.0), 1.0)
    return value * value * value * (value * (value * 6 - 15) + 10)


def ramp(time, start, end):
    return ease((time - start) / (end - start))


def pulse(time, start, end, fade=0.5):
    return ramp(time, start, start + fade) * (1 - ramp(time, end - fade, end))


def mix(first, second, amount):
    if isinstance(first, (tuple, list)):
        return tuple(mix(a, b, amount) for a, b in zip(first, second))
    return first + (second - first) * amount


def anchor(camera, gap, x, y):
    position, quaternion, distance, lens, shift = camera
    depth = distance + gap
    view_width = 36 / lens * depth
    view_height = view_width * 9 / 16
    right = quaternion @ Vector((1, 0, 0))
    up = quaternion @ Vector((0, 1, 0))
    forward = quaternion @ Vector((0, 0, -1))
    offset = right * (x + shift) * view_width + up * y * view_height
    return position + forward * depth + offset, view_height


def outline(width, height, corner, steps=12):
    half_width, half_height = width / 2, height / 2
    centers = [
        (half_width - corner, half_height - corner, 0),
        (corner - half_width, half_height - corner, 90),
        (corner - half_width, corner - half_height, 180),
        (half_width - corner, corner - half_height, 270),
    ]
    points = []
    for center_x, center_z, start in centers:
        for step in range(steps + 1):
            angle = math.radians(start + 90 * step / steps)
            points.append(
                (center_x + corner * math.cos(angle), center_z + corner * math.sin(angle))
            )
    return points


def profile(depth, fillet, steps=6):
    half = depth / 2
    front = [
        (fillet * (1 - math.sin(a)), -half + fillet * (1 - math.cos(a)))
        for a in (math.pi / 2 * i / steps for i in range(steps + 1))
    ]
    back = [(inset, -y) for inset, y in reversed(front)]
    return front + back


def fill_slab(mesh, width, height, depth, corner, fillet):
    bm = bmesh.new()
    rings = []
    for inset, y in profile(depth, fillet):
        points = outline(width - 2 * inset, height - 2 * inset, corner - inset)
        rings.append([bm.verts.new((x, y, z)) for x, z in points])
    for lower, upper in zip(rings, rings[1:]):
        for index in range(len(lower)):
            following = (index + 1) % len(lower)
            bm.faces.new((lower[index], lower[following], upper[following], upper[index]))
    front = bm.faces.new(rings[0])
    back = bm.faces.new(rings[-1][::-1])
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    for face in bm.faces:
        face.smooth = True
        face.material_index = 0
    front.material_index, back.material_index = 2, 1
    for plate in (front, back):
        for edge in plate.edges:
            edge.smooth = False
    bm.to_mesh(mesh)
    bm.free()


def fill_screen(mesh, width, height, corner, y):
    bm = bmesh.new()
    layer = bm.loops.layers.uv.new("UVMap")
    points = outline(width, height, corner)
    face = bm.faces.new([bm.verts.new((x, y, z)) for x, z in points])
    if face.normal.y > 0:
        face.normal_flip()
    for loop in face.loops:
        x, _, z = loop.vert.co
        loop[layer].uv = (x / width + 0.5, z / height + 0.5)
    bm.to_mesh(mesh)
    bm.free()


def principled(name, color, **inputs):
    material = bpy.data.materials.new(name)
    material.use_nodes = True
    node = material.node_tree.nodes["Principled BSDF"]
    node.inputs["Base Color"].default_value = color
    for key, value in inputs.items():
        node.inputs[key.replace("_", " ")].default_value = value
    return material


def emissive(name, color, strength=1.0):
    return principled(
        name, BLACK, Emission_Color=color, Emission_Strength=strength, Roughness=0.5
    )


def black_glass():
    return principled("black glass", BLACK, Roughness=0.08, Coat_Weight=1.0)


def glass(name, color, roughness=0.02):
    return principled(
        name, color, Transmission_Weight=1.0, Roughness=roughness, IOR=1.45
    )


def link_object(obj, parent=None):
    bpy.context.scene.collection.objects.link(obj)
    obj.parent = parent
    return obj


def make_empty(name, parent=None):
    return link_object(bpy.data.objects.new(name, None), parent)


def make_mesh_object(name, mesh, materials, parent=None):
    for material in materials:
        mesh.materials.append(material)
    return link_object(bpy.data.objects.new(name, mesh), parent)


def primitive(kind, name, material, parent=None, location=(0, 0, 0), scale=(1, 1, 1),
              rotation=(0, 0, 0), **options):
    operators = {
        "cube": bpy.ops.mesh.primitive_cube_add,
        "sphere": bpy.ops.mesh.primitive_uv_sphere_add,
        "cylinder": bpy.ops.mesh.primitive_cylinder_add,
        "torus": bpy.ops.mesh.primitive_torus_add,
        "cone": bpy.ops.mesh.primitive_cone_add,
    }
    operators[kind](**options)
    obj = bpy.context.object
    bpy.context.scene.collection.objects.unlink(obj)
    obj.name = name
    obj.data.materials.append(material)
    for polygon in obj.data.polygons:
        polygon.use_smooth = True
    obj.location, obj.scale = location, scale
    obj.rotation_euler = [math.radians(angle) for angle in rotation]
    return link_object(obj, parent)


def box(name, material, size, parent=None, location=(0, 0, 0), bevel=0.0):
    obj = primitive("cube", name, material, parent, location, size, size=1)
    if bevel:
        modifier = obj.modifiers.new("bevel", "BEVEL")
        modifier.width, modifier.segments = bevel, 3
    return obj
