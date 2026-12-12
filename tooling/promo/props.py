import math
import random

import bmesh
import bpy
from mathutils import Vector

from parts import (
    OUT, FONTS, srgb, GOLD, CREAM, ramp, pulse, mix, anchor, fill_slab, principled,
    emissive, link_object, make_empty, make_mesh_object, primitive, box,
)


class Prop:
    def __init__(self, window, root, moving, motion=None, effect=None, grow=True,
                 gaps=()):
        self.window, self.root, self.gaps = window, root, gaps
        self.moving = [root] + [obj for obj in moving if obj is not root]
        self.motion, self.effect, self.grow = motion, effect, grow
        self.family = [root] + list(root.children_recursive)

    def active(self, time):
        return self.window[0] - 0.1 <= time <= self.window[1] + 0.1

    def presence(self, time):
        value = pulse(time, self.window[0], self.window[1], 0.7)
        for start, end in self.gaps:
            value *= 1 - pulse(time, start, end, 0.6)
        return value

    def pose(self, time):
        if not (self.motion and self.active(time)):
            return
        self.root.scale = (1, 1, 1)
        self.motion(time)
        if self.grow:
            self.root.scale = self.root.scale * max(self.presence(time), 0.001)

    def update(self, time):
        shown = self.presence(time) > 0.001
        for obj in self.family:
            obj.hide_render = not shown
        if self.effect and shown:
            self.effect(time)


def place(obj, location, rotation=(0, 0, 0), scale=1.0):
    obj.location = location
    obj.rotation_euler = rotation
    obj.scale = (scale,) * 3


def build_snitch():
    root = make_empty("snitch")
    gold = principled("snitch gold", GOLD, Metallic=1.0, Roughness=0.18)
    silver = principled("snitch wing", (0.9, 0.88, 0.8, 1), Metallic=1.0, Roughness=0.3)
    primitive("sphere", "snitch body", gold, root, scale=(0.16, 0.16, 0.16),
              segments=48, ring_count=24)
    wings = []
    for side in (-1, 1):
        pivot = make_empty("wing", root)
        primitive("sphere", "wing blade", silver, pivot, (side * 0.32, 0, 0.03),
                  (0.34, 0.012, 0.07), segments=24, ring_count=12)
        wings.append((pivot, side))

    def path(time):
        if time < 9.9:
            progress = (time - 7.6) / 2.3
            return (mix(-6.5, 6.5, progress), 3.0, 1.0 + 0.8 * math.sin(progress * 9), 1.0)
        progress = (time - 9.9) / 2.1
        return (mix(7.0, -7.0, progress), -2.8, -0.3 + 0.9 * math.sin(progress * 7), 1.5)

    def motion(time):
        x, y, z, size = path(time)
        place(root, (x, y, z), (0, 0.3 * math.sin(time * 5), 0), size)
        for pivot, side in wings:
            pivot.rotation_euler = (0, side * math.sin(time * 42) * 0.75, 0)

    return Prop((7.6, 12.0), root, [root] + [pivot for pivot, _ in wings], motion)


def picture(name, material, width, height, parent, y):
    mesh = bpy.data.meshes.new(name)
    bm = bmesh.new()
    layer = bm.loops.layers.uv.new("UVMap")
    corners = [(-1, -1), (1, -1), (1, 1), (-1, 1)]
    face = bm.faces.new(
        [bm.verts.new((x * width / 2, y, z * height / 2)) for x, z in corners]
    )
    if face.normal.y > 0:
        face.normal_flip()
    for loop in face.loops:
        x, _, z = loop.vert.co
        loop[layer].uv = (x / width + 0.5, z / height + 0.5)
    bm.to_mesh(mesh)
    bm.free()
    return make_mesh_object(name, mesh, [material], parent)


def cover_material(name):
    material = principled(name, (1, 1, 1, 1), Roughness=0.4, Coat_Weight=0.3)
    tree = material.node_tree
    texture = tree.nodes.new("ShaderNodeTexImage")
    texture.image = bpy.data.images.load(str(OUT / "covers" / f"{name}.jpg"))
    tree.links.new(texture.outputs["Color"],
                   tree.nodes["Principled BSDF"].inputs["Base Color"])
    return material


def build_books():
    root = make_empty("books")
    pages = principled("pages", srgb("#e8dfc8"), Roughness=0.9)
    shelf = [
        ("hobbit", (-2.6, 2.4, 0.85), 0.0),
        ("dune", (-3.0, 3.0, -0.85), 1.7),
        ("circe", (-1.5, 1.5, -0.95), 3.1),
        ("nineteen", (-1.4, 3.0, 1.0), 4.4),
        ("prince", (1.0, 3.0, 0.95), 5.2),
        ("library", (1.0, 2.4, -0.95), 2.3),
    ]
    books = []
    for name, home, phase in shelf:
        book = make_empty(name, root)
        box("body", pages, (0.6, 0.1, 0.9), book, bevel=0.01)
        picture("cover", cover_material(name), 0.6, 0.9, book, -0.0508)
        books.append((book, home, phase))

    def motion(time):
        for book, home, phase in books:
            drift = time * 0.8 + phase
            place(book,
                  (home[0] + 0.12 * math.sin(drift), home[1], home[2] + 0.15 * math.cos(drift * 0.8)),
                  (0.12 * math.sin(drift * 0.7), 0.1 * math.sin(drift * 0.5),
                   0.55 * math.sin(drift * 0.45)), 0.85)

    return Prop((13.0, 21.8), root, [book for book, _, _ in books], motion)


def build_letters():
    root = make_empty("letters")
    paper = principled("paper", CREAM, Roughness=0.8)
    wax = principled("wax", srgb("#7a0f10"), Roughness=0.3)
    ink = principled("ink", (0.02, 0.02, 0.02, 1), Roughness=0.8)
    letters = []
    for index in range(9):
        letter = make_empty(f"letter{index}", root)
        box("sheet", paper, (0.64, 0.02, 0.44), letter, bevel=0.004)
        primitive("cylinder", "seal", wax, letter, (0, -0.016, -0.04),
                  (0.07, 0.07, 0.01), (90, 0, 0), vertices=24)
        for height in (0.07, 0.11):
            box("line", ink, (0.32, 0.004, 0.012), letter, (0, -0.012, height))
        letters.append(letter)

    def motion(time):
        for index, letter in enumerate(letters):
            progress = (time - 22.3 - 0.42 * index) / 3.4
            angle = math.tau * (0.5 * progress + index / 9)
            radius = 2.2 + 0.4 * math.sin(index * 1.7)
            location = (
                -0.9 + radius * math.cos(angle),
                3.0 + radius * math.sin(angle),
                -3.2 + 6.4 * progress,
            )
            spin = (
                0.5 * math.sin(time * 0.9 + index),
                0.6 * math.sin(time * 0.7 + index),
                0.7 * math.sin(time * 0.5 + index * 2),
            )
            shown = 0 < progress < 1
            place(letter, location, spin, 1.0 if shown else 0.0)

    return Prop((22.2, 29.8), root, letters, motion)


def build_alice():
    root = make_empty("alice")
    gold = principled("watch gold", GOLD, Metallic=1.0, Roughness=0.2)
    face = principled("watch face", srgb("#f4ecd8"), Roughness=0.4)
    ink = principled("watch ink", (0.02, 0.02, 0.02, 1), Roughness=0.5)
    watch = make_empty("watch", root)
    primitive("torus", "case", gold, watch, rotation=(90, 0, 0),
              major_radius=0.5, minor_radius=0.05, major_segments=64)
    primitive("cylinder", "face", face, watch, (0, 0.02, 0), (0.48, 0.48, 0.02),
              (90, 0, 0), vertices=64)
    primitive("cylinder", "crown", gold, watch, (0, 0, 0.58), (0.07, 0.07, 0.08))
    primitive("torus", "bow", gold, watch, (0, 0, 0.72), rotation=(90, 0, 0),
              major_radius=0.1, minor_radius=0.025)
    for tick in range(12):
        angle = math.tau * tick / 12
        box("tick", ink, (0.02, 0.01, 0.07), watch,
            (0.4 * math.sin(angle), -0.012, 0.4 * math.cos(angle)))
    hands = []
    for length in (0.3, 0.2):
        pivot = make_empty("hand", watch)
        box("hand blade", ink, (0.025, 0.012, length), pivot, (0, -0.03, length / 2))
        hands.append(pivot)
    bottle = make_empty("bottle", root)
    tint = principled("bottle glass", (0.7, 0.95, 0.95, 1), Alpha=0.22,
                     Roughness=0.0, Specular_IOR_Level=1.0)
    potion = emissive("potion", srgb("#c04fd0"), 1.4)
    primitive("cylinder", "body", tint, bottle, scale=(0.22, 0.22, 0.55), vertices=48)
    primitive("cylinder", "potion", potion, bottle, (0, 0, -0.06), (0.18, 0.18, 0.4),
              vertices=48)
    primitive("cylinder", "neck", tint, bottle, (0, 0, 0.42), (0.09, 0.09, 0.22))
    primitive("cylinder", "cork", principled("cork", srgb("#a0703e"), Roughness=0.9),
              bottle, (0, 0, 0.58), (0.07, 0.07, 0.1))
    label = principled("label", srgb("#f4ecd8"), Roughness=0.8)
    box("label", label, (0.3, 0.01, 0.2), bottle, (0, -0.225, -0.05))
    text = bpy.data.curves.new("drink", "FONT")
    text.body, text.size = "DRINK\nME", 0.07
    text.font = bpy.data.fonts.load(FONTS["bold"])
    text.align_x, text.align_y = "CENTER", "CENTER"
    text.materials.append(ink)
    note = link_object(bpy.data.objects.new("drink", text), bottle)
    note.location, note.rotation_euler = (0, -0.235, -0.05), (math.pi / 2, 0, 0)
    suits = [("♥", (0.75, 0.04, 0.06, 1)), ("♠", (0.03, 0.03, 0.03, 1)),
             ("♦", (0.75, 0.04, 0.06, 1)), ("♣", (0.03, 0.03, 0.03, 1)),
             ("♥", (0.75, 0.04, 0.06, 1))]
    cards = []
    for index, (symbol, color) in enumerate(suits):
        card = make_empty(f"card{index}", root)
        box("card", principled("card", (0.95, 0.95, 0.93, 1), Roughness=0.6),
            (0.36, 0.008, 0.52), card, bevel=0.006)
        mark = bpy.data.curves.new("suit", "FONT")
        mark.body, mark.size = symbol, 0.3
        mark.font = bpy.data.fonts.load(FONTS["symbols"])
        mark.align_x, mark.align_y = "CENTER", "CENTER"
        mark.materials.append(principled("suit", color, Roughness=0.4))
        suit = link_object(bpy.data.objects.new("suit", mark), card)
        suit.location, suit.rotation_euler = (0, -0.006, 0), (math.pi / 2, 0, 0)
        cards.append(card)

    def motion(time):
        local = time - 31.4
        place(watch, (-2.0, 2.0, 1.0 + 0.06 * math.sin(time * 1.3)),
              (0, 0, math.radians(18 * math.sin(time * 0.8))), 1.0)
        hands[0].rotation_euler = (0, -local * 3.2, 0)
        hands[1].rotation_euler = (0, -local * 0.27, 0)
        place(bottle, (-2.3, 1.6, -1.0 + 0.05 * math.sin(time * 1.1)),
              (0, 0.3 * math.sin(time * 0.7), math.radians(-14)), 1.0)
        for index, card in enumerate(cards):
            fall = (local * 0.55 + index * 0.37) % 2.0
            x = -1.2 + 0.7 * index + 0.2 * math.sin(time + index)
            place(card, (x, 2.0 + index * 0.3, 3.3 - 3.0 * fall),
                  (time * 0.8 + index, time * 0.6, time * 0.9 + index * 3), 1.0)

    moving = [watch, bottle, *hands, *cards]
    return Prop((31.4, 39.8), root, moving, motion)


def asteroid_surface():
    material = principled("asteroid", srgb("#c9a66b"), Roughness=0.9)
    tree = material.node_tree
    noise = tree.nodes.new("ShaderNodeTexNoise")
    noise.inputs["Scale"].default_value = 5.0
    noise.inputs["Detail"].default_value = 9.0
    ramp_node = tree.nodes.new("ShaderNodeValToRGB")
    ramp_node.color_ramp.elements[0].color = srgb("#8a6a43")
    ramp_node.color_ramp.elements[1].color = srgb("#dcbb80")
    bump = tree.nodes.new("ShaderNodeBump")
    bump.inputs["Strength"].default_value = 0.6
    tree.links.new(noise.outputs["Fac"], ramp_node.inputs["Fac"])
    tree.links.new(noise.outputs["Fac"], bump.inputs["Height"])
    shader = tree.nodes["Principled BSDF"]
    tree.links.new(ramp_node.outputs["Color"], shader.inputs["Base Color"])
    tree.links.new(bump.outputs["Normal"], shader.inputs["Normal"])
    return material


def surface_point(planet, direction, radius, lift=0.0):
    unit = Vector(direction).normalized()
    obj = make_empty("anchor", planet)
    obj.location = unit * (radius + lift)
    obj.rotation_euler = unit.to_track_quat("Z", "Y").to_euler()
    return obj


def build_volcanoes(planet, radius):
    rock = principled("volcano", srgb("#4a3a30"), Roughness=0.95)
    lava = emissive("lava", srgb("#ff6a1c"), 5.0)
    for direction, size, active in (((1, -0.5, 0.35), 0.1, True),
                                    ((-0.9, -0.6, -0.1), 0.075, True),
                                    ((0.2, -0.9, -0.55), 0.06, False)):
        anchor = surface_point(planet, direction, radius, size * 0.4)
        primitive("cone", "volcano", rock, anchor, scale=(size, size, size * 0.9),
                  radius1=1.0, radius2=0.35, depth=1, vertices=24)
        if active:
            primitive("cylinder", "crater", lava, anchor, (0, 0, size * 0.43),
                      (size * 0.34, size * 0.34, size * 0.04), vertices=16)


def build_rose(planet, radius):
    rose = make_empty("rose", planet)
    rose.location = (0, 0, radius)
    green = principled("stem", srgb("#3c8a45"), Roughness=0.6)
    petal = principled("petal", srgb("#d8203a"), Roughness=0.35, Coat_Weight=0.5,
                       Emission_Color=srgb("#ff2a4a"), Emission_Strength=0.7)
    primitive("cylinder", "stem", green, rose, (0, 0, 0.13), (0.01, 0.01, 0.26),
              vertices=12)
    for side, height in ((-1, 0.09), (1, 0.15)):
        primitive("sphere", "leaf", green, rose, (side * 0.045, 0, height),
                  (0.05, 0.012, 0.022), (0, side * 25, 0), segments=16, ring_count=8)
    for ring, count, lift, spread, size in ((0, 6, 0.28, 0.045, 0.05),
                                            (1, 5, 0.3, 0.022, 0.04)):
        for index in range(count):
            angle = math.tau * (index + 0.5 * ring) / count
            primitive("sphere", "petal", petal, rose,
                      (spread * math.cos(angle), spread * math.sin(angle), lift),
                      (size * 0.7, size * 0.35, size), (0, 0, math.degrees(angle) + 90),
                      segments=16, ring_count=10)
    primitive("sphere", "bud", petal, rose, (0, 0, 0.31), (0.03, 0.03, 0.035),
              segments=16, ring_count=10)
    light_data = bpy.data.lights.new("rose glow", "POINT")
    light_data.color, light_data.energy = (1.0, 0.35, 0.4), 6
    link_object(bpy.data.objects.new("rose glow", light_data), rose).location = (0, -0.1, 0.3)


def build_bell_jar(planet, radius):
    jar = make_empty("jar", planet)
    jar.location = (0, 0, radius)
    glass_material = principled("dome", (1, 1, 1, 1), Alpha=0.12, Roughness=0.0,
                                Specular_IOR_Level=1.0)
    brass = principled("jar brass", GOLD, Metallic=1.0, Roughness=0.3)
    primitive("sphere", "dome", glass_material, jar, (0, 0, 0.28), (0.26, 0.26, 0.3),
              segments=48, ring_count=24)
    primitive("torus", "base", brass, jar, (0, 0, 0.005), major_radius=0.265,
              minor_radius=0.02, major_segments=48)
    primitive("sphere", "knob", brass, jar, (0, 0, 0.59), (0.028, 0.028, 0.028))


def build_asteroid(root):
    planet = make_empty("planet", root)
    radius = 0.62
    primitive("sphere", "rock", asteroid_surface(), planet, scale=(radius,) * 3,
              segments=96, ring_count=48)
    build_volcanoes(planet, radius)
    build_rose(planet, radius)
    build_bell_jar(planet, radius)
    return planet


def build_night():
    root = make_empty("night")
    star = emissive("star", (1, 1, 1, 1), 6.0)
    generator = random.Random(5)
    for index in range(110):
        size = generator.uniform(0.004, 0.014)
        location = (generator.uniform(-6, 5), generator.uniform(2, 8),
                    generator.uniform(-3.4, 3.6))
        primitive("sphere", "star", star, root, location, (size,) * 3,
                  segments=8, ring_count=6)
    planet = build_asteroid(root)
    comet = make_empty("comet", root)
    primitive("cone", "comet head", emissive("comet", (1, 1, 1, 1), 12.0), comet,
              (0, 0, 0), (0.025, 0.025, 1.2), (0, 90, 0), radius1=1, depth=1)

    def motion(time):
        place(planet, (-3.0, 2.4, 0.85 + 0.06 * math.sin(time * 1.2)),
              (0.4, 0, time * 0.2), 0.7)
        progress = (time - 42.8) / 0.6
        shown = 0 < progress < 1
        place(comet, (mix(4.5, -4.5, progress), 5.0, mix(3.2, -1.2, progress)),
              (0, 0, 0), 1.0 if shown else 0.0)
        comet.rotation_euler = (0, math.radians(-25), 0)
        star.node_tree.nodes["Principled BSDF"].inputs["Emission Strength"].default_value = (
            5.0 + math.sin(time * 2.1)
        )

    return Prop((40.2, 46.8), root, [planet, comet], motion, grow=False)


def build_embers():
    root = make_empty("embers")
    glow = emissive("ember", srgb("#ff5a14"), 4.0)
    generator = random.Random(11)
    embers = []
    for index in range(55):
        size = generator.uniform(0.015, 0.05)
        ember = primitive("sphere", "ember", glow, root, scale=(size,) * 3,
                          segments=8, ring_count=6)
        embers.append((ember, generator.uniform(-3.2, 2.2), generator.uniform(0, 4),
                       generator.uniform(0.4, 0.9), generator.uniform(0, 9), size))
    light_data = bpy.data.lights.new("ember glow", "POINT")
    light_data.color = (1.0, 0.45, 0.15)
    light = link_object(bpy.data.objects.new("ember glow", light_data), root)

    def motion(time):
        for ember, x, y, speed, phase, size in embers:
            rise = (time * speed + phase) % 9.0
            place(ember, (x + 0.3 * math.sin(time + phase), y, -3.5 + rise),
                  scale=size * (1.0 + 0.4 * math.sin(time * 5 + phase)))
        light.location = (0.5, -1.0, -1.4)

    def effect(time):
        light_data.energy = 260 * pulse(time, 46.6, 53.0, 1.0)

    return Prop((46.6, 53.0), root, [e[0] for e in embers], motion, effect, False)


def build_logo():
    root = make_empty("logo")
    tile_material = principled("tile", srgb("#F6EFE6"), Roughness=0.45, Coat_Weight=0.4)
    mesh = bpy.data.meshes.new("tile")
    fill_slab(mesh, 1.5, 1.5, 0.12, 0.34, 0.03)
    make_mesh_object("tile", mesh, [tile_material] * 3, root)
    unit = 1.5 / 108

    def svg(x, y):
        return ((54 + (x - 54) * 1.3 - 54) * unit, -(54 + (y - 54) * 1.3 - 54) * unit)

    books = [
        ("#E4572E", 34, 34, 13, 38, 0),
        ("#2B2420", 49, 29, 12, 43, 0),
        ("#D9A441", 63, 38, 12, 34, 12),
        ("#2B2420", 29, 74, 50, 5, 0),
    ]
    for code, x, y, width, height, tilt in books:
        center = svg(x + width / 2, y + height / 2)
        if tilt:
            offset_x, offset_y = x + width / 2 - 66, y + height / 2 - 72
            angle = math.radians(tilt)
            rotated = (offset_x * math.cos(angle) - offset_y * math.sin(angle),
                       offset_x * math.sin(angle) + offset_y * math.cos(angle))
            center = svg(66 + rotated[0], 72 + rotated[1])
        material = principled("spine", srgb(code), Roughness=0.35, Coat_Weight=0.5)
        size = (width * 1.3 * unit, 0.09, height * 1.3 * unit)
        piece = box("spine", material, size, root, (center[0], -0.1, center[1]), 0.012)
        piece.rotation_euler = (0, math.radians(tilt), 0)

    def motion(time):
        grow = ramp(time, 53.0, 54.4)
        overshoot = grow + 0.08 * math.sin(grow * math.pi)
        sway = math.radians(8 * math.sin((time - 53) * 0.9))
        place(root, (0, 0, 0.5), (0, 0, sway), max(overshoot, 0.001))

    return Prop((53.0, 58.5), root, [root], motion, grow=False)


def build_props():
    return [
        build_snitch(), build_books(), build_letters(), build_alice(),
        build_night(), build_embers(), build_logo(),
    ]
