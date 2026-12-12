import math
import os
import sys
from pathlib import Path

import bpy
from mathutils import Matrix, Quaternion, Vector

sys.path.insert(0, str(Path(__file__).resolve().parent))
from parts import (
    OUT, FONTS, srgb, CHAMPAGNE, TERRACOTTA, BLACK, INK, ease, ramp, pulse, mix, anchor,
    fill_slab, fill_screen, principled, emissive, black_glass, link_object, make_empty,
    make_mesh_object, primitive, box,
)
from props import build_props


FRAMES = OUT / os.environ.get("PROMO_FRAMES", "frames")
FPS = int(os.environ.get("PROMO_FPS", 30))
HEIGHT = int(os.environ.get("PROMO_HEIGHT", 1080))
SAMPLES = int(os.environ.get("PROMO_SAMPLES", 64))
EXTENSION = os.environ.get("PROMO_FORMAT", "png")
SUFFIX = os.environ.get("PROMO_SUFFIX", "")
CAPTIONS_VISIBLE = os.environ.get("PROMO_CAPTIONS", "1") == "1"
DURATION = 58
LIGHTS_OUT = 40.0
PHONE = dict(width=0.93, height=2.0, depth=0.085, corner=0.14, bezel=0.022)
TABLET = dict(width=1.78, height=2.3, depth=0.07, corner=0.12, bezel=0.07)
WALL_COLORS = [
    (0.0, "#F5EDE4"),
    (11.5, "#F5EDE4"),
    (12.8, "#F4DCCD"),
    (21.2, "#F4DCCD"),
    (22.5, "#EFDDBF"),
    (29.2, "#EFDDBF"),
    (30.6, "#E3DCEB"),
    (39.0, "#E3DCEB"),
    (41.6, "#0B0D1A"),
    (45.5, "#0B0D1A"),
    (46.8, "#1F1110"),
    (51.5, "#1F1110"),
    (53.4, "#E9CDB6"),
]
CAMERA_KEYS = [
    (0.0, (-0.1, 0, 0.55, 20, 6, 4.2, 0, 85, 0.22)),
    (2.4, (-0.05, 0, 0.4, 10, 4, 5.0, 0, 85, 0.22)),
    (5.0, (0, 0, 0, -6, 3, 9.6, 0, 85, 0.2)),
    (8.5, (0, 0, 0.1, -18, 4, 9.2, 0, 85, 0.2)),
    (11.8, (0, 0, 0.1, 12, -4, 9.2, 0, 85, 0.2)),
    (14.2, (0, 0, 0.2, 18, 6, 6.8, 0, 85, 0.2)),
    (16.4, (0, 0, 0.3, 6, 3, 4.6, 0, 85, 0.14)),
    (19.2, (0, 0, 0, 18, 6, 8.0, 0, 85, 0.2)),
    (21.8, (0, 0, 0, 0, 8, 9.5, 0, 85, 0.2)),
    (24.6, (0, 0, 0.1, 14, 10, 8.8, 0, 85, 0.2)),
    (27.4, (0, 0, 0.1, -12, 6, 8.0, 0, 85, 0.2)),
    (29.8, (0, 0, 0, 0, 4, 11.5, 0, 85, 0.2)),
    (32.2, (0, 0, 0, 24, 6, 11.5, 0, 85, 0.2)),
    (34.4, (0.1, 0, 0.3, 8, -2, 4.6, 0, 85, 0.0)),
    (37.0, (0, 0, 0.4, -14, 4, 3.8, 0, 85, 0.0)),
    (38.4, (0, 0, 0, -6, 2, 9.5, 0, 85, 0.2)),
    (39.8, (0, 0, 0, -4, 2, 12.0, 0, 85, 0.2)),
    (42.2, (0, 0, 0, 20, 8, 13.5, 0, 85, 0.2)),
    (44.6, (0, 0, 0, 6, 4, 12.5, 0, 85, 0.2)),
    (46.8, (0, 0, -0.1, 0, 2, 7.0, 0, 85, 0.1)),
    (47.6, (0, 0, -0.4, 0, 2, 5.0, 0, 85, 0.2)),
    (48.8, (0, 0, -0.4, -4, 2, 4.8, 0, 85, 0.2)),
    (50.4, (0, 0, 0, -12, 3, 6.6, 0, 85, 0.2)),
    (53.0, (0, 0, 0, 0, 0, 11.0, 0, 85, 0.0)),
    (58.0, (0, 0, 0, 0, 0, 13.0, 0, 85, 0.0)),
]
DEVICE_KEYS = [
    (0.0, (0, 0, -0.15, -8, 4, 196), False),
    (2.4, (0, 0, 0, -4, 2, 180), False),
    (5.0, (0, 0, 0, 0, 0, 0), True),
    (8.2, (0, 0, 0.05, -4, 0, -10), False),
    (10.6, (0.05, 0, -0.05, 3, 0, 8), False),
    (14.4, (-0.1, 0, 0.1, -8, 0, 14), False),
    (16.4, (0, 0, 0, -3, 0, -4), False),
    (19.0, (0, 0, 0.1, 6, 0, 18), False),
    (21.6, (0, 0, 0, 0, 0, 0), True),
    (25.0, (0, 0, 0.05, 3, -2, -8), False),
    (28.9, (0, 0, 0.1, 3, 0, 6), False),
    (32.0, (0, 0, 0.05, 0, 0, 0), True),
    (34.0, (0, 0, 0, -6, 0, -2), False),
    (36.5, (0.1, 0, 0, 4, 0, 15), False),
    (39.2, (0, 0, 0.1, 0, 0, 0), True),
    (41.5, (0, 0, 0.35, -8, 0, -14), False),
    (44.0, (0, 0, 0.2, 4, 0, 10), False),
    (46.8, (0, 0, 0, 0, 0, 0), True),
    (49.5, (0, 0, 0.05, 2, 0, -10), False),
    (51.5, (0, 0, 0.1, -6, 0, 10), False),
    (52.4, (0, 0, 0.2, 0, 0, 0), False),
    (53.6, (0, 0, 0.9, 12, 0, 0), False),
]
FLIP_LENGTH = 2.8
FLIPS = [
    (12.3, (0, 0, 1), 360),
    (23.35, (1, 0, 0), 360),
    (30.9, (1, 0, 1), 360),
    (45.6, (-1, 0, 1), 360),
    (49.3, (-1, 0, 0), 360),
    (53.4, (0, 0, 1), 180),
]
CAPTIONS = [
    ("Books, offline.", 0.8, 3.6, -0.27, 0.0, 0.11),
    ("Your whole library.", 5.6, 9.4, -0.22, 0.05, 0.1),
    ("Find anything.", 13.8, 16.2, -0.27, 0.05, 0.085),
    ("Typos included.", 18.6, 21.4, -0.27, 0.05, 0.085),
    ("But there is more.", 22.4, 25.6, -0.22, 0.05, 0.1),
    ("Every genre. Every series.", 27.2, 29.8, -0.22, 0.05, 0.075),
    ("Read anything.", 32.0, 34.0, -0.26, 0.05, 0.09),
    ("EPUB  PDF  MOBI  FB2  CBZ  TXT", 37.6, 39.8, -0.22, 0.05, 0.05),
    ("Lights out.", 40.9, 44.6, -0.22, 0.05, 0.11),
    ("Listen in.", 46.9, 49.2, -0.22, 0.05, 0.11),
    ("Your year, wrapped.", 50.0, 52.6, -0.22, 0.05, 0.085),
    ("Shelf", 54.0, 58.0, 0.0, -0.2, 0.13),
    ("Free. Open source. Offline.", 54.8, 58.0, 0.0, -0.31, 0.04),
    ("github.com/tn3w/Shelf", 55.4, 58.0, 0.0, -0.39, 0.036),
]
CAPTION_GAP = 1.2
LIGHT_RIG = [
    ("key", (-4, -7, 6), (5, 5), 700, 220),
    ("fill", (6, -6, 2), (6, 6), 160, 20),
    ("rim_left", (-4.5, 3, 1), (0.8, 7), 600, 350),
    ("rim_right", (4.5, 3, 1), (0.8, 7), 600, 350),
    ("top", (0, -2, 8), (4, 4), 220, 40),
]


def stops(keys):
    def evaluate(time):
        if time <= keys[0][0]:
            return keys[0][1]
        for (start, first), (end, second) in zip(keys, keys[1:]):
            if time <= end:
                return mix(first, second, ramp(time, start, end))
        return keys[-1][1]

    return evaluate


def tangents(keys):
    result = []
    for index, key in enumerate(keys):
        rest = len(key) > 2 and key[2]
        if rest or index in (0, len(keys) - 1):
            result.append(tuple(0.0 for _ in key[1]))
            continue
        before, after = keys[index - 1], keys[index + 1]
        span = after[0] - before[0]
        result.append(tuple((b - a) / span for a, b in zip(before[1], after[1])))
    return result


def flow(keys):
    slopes = tangents(keys)

    def evaluate(time):
        if time <= keys[0][0]:
            return tuple(keys[0][1])
        if time >= keys[-1][0]:
            return tuple(keys[-1][1])
        index = max(i for i in range(len(keys) - 1) if keys[i][0] <= time)
        start, end = keys[index][0], keys[index + 1][0]
        step, s = end - start, (time - start) / (end - start)
        h00, h10 = 2 * s**3 - 3 * s**2 + 1, s**3 - 2 * s**2 + s
        h01, h11 = -2 * s**3 + 3 * s**2, s**3 - s**2
        return tuple(
            h00 * p0 + h10 * step * m0 + h01 * p1 + h11 * step * m1
            for p0, p1, m0, m1 in zip(
                keys[index][1], keys[index + 1][1], slopes[index], slopes[index + 1]
            )
        )

    return evaluate


def smooth(track, sigma):
    offsets = [sigma * (index / 8 - 1) * 2.5 for index in range(17)]
    weights = [math.exp(-0.5 * (offset / sigma) ** 2) for offset in offsets]
    total = sum(weights)

    def evaluate(time):
        samples = [track(time + offset) for offset in offsets]
        return tuple(
            sum(weight * value for weight, value in zip(weights, channel)) / total
            for channel in zip(*samples)
        )

    return evaluate


camera_track = smooth(flow(CAMERA_KEYS), 0.3)
device_track = smooth(flow(DEVICE_KEYS), 0.22)
wall_track = stops([(time, srgb(code)[:3]) for time, code in WALL_COLORS])


def flip_rotation(time):
    rotation = Quaternion()
    for center, axis, degrees in FLIPS:
        progress = ease((time - center) / FLIP_LENGTH + 0.5)
        turn = Quaternion(Vector(axis).normalized(), math.radians(degrees * progress))
        rotation = rotation @ turn
    return rotation


def darkness(time):
    return ramp(time, LIGHTS_OUT, LIGHTS_OUT + 1.6) * (1 - ramp(time, 52.4, 53.6))


def morph(time):
    return ramp(time, 30.0, 31.8) * (1 - ramp(time, 44.9, 46.2))


def screen_mix(time):
    return ramp(time, 30.5, 31.6) * (1 - ramp(time, 45.2, 46.0))


def device_scale(time):
    return 1 - ramp(time, 52.8, 53.9)


def rotation_matrix(pitch, roll, yaw):
    return (
        Matrix.Rotation(math.radians(yaw), 4, "Z")
        @ Matrix.Rotation(math.radians(pitch), 4, "X")
        @ Matrix.Rotation(math.radians(roll), 4, "Y")
    )


def device_pose(time):
    x, y, z, pitch, roll, yaw = device_track(time)
    bob = math.sin(time * 1.45) * 0.025
    sway = math.sin(time * 0.9) * 1.2
    quaternion = rotation_matrix(pitch + sway, roll, yaw).to_quaternion()
    return Vector((x, y, z + bob)), quaternion @ flip_rotation(time)


def camera_pose(time):
    tx, ty, tz, azimuth, elevation, distance, roll, lens, shift = camera_track(time)
    azimuth += math.sin(time * 0.5) * 0.8
    elevation += math.sin(time * 0.37 + 1) * 0.5
    azimuth, elevation = math.radians(azimuth), math.radians(elevation)
    target = Vector((tx, ty, tz)) + Vector(device_track(time)[:3]) * 0.8 * device_scale(time)
    offset = Vector(
        (
            math.sin(azimuth) * math.cos(elevation),
            -math.cos(azimuth) * math.cos(elevation),
            math.sin(elevation),
        )
    )
    position = target + offset * distance
    quaternion = (target - position).to_track_quat("-Z", "Y")
    quaternion = quaternion @ Quaternion((0, 0, -1), math.radians(roll))
    return position, quaternion, distance, lens, -shift


class Device:
    def __init__(self):
        self.root = make_empty("device")
        self.frame = principled("frame", CHAMPAGNE, Metallic=1.0, Roughness=0.22)
        self.back = principled(
            "back", TERRACOTTA, Roughness=0.55, Coat_Weight=0.6, Coat_Roughness=0.35
        )
        self.front = principled("front", BLACK, Roughness=0.04, Specular_IOR_Level=0.8)
        self.body = bpy.data.meshes.new("body")
        self.body_object = make_mesh_object(
            "body", self.body, [self.frame, self.back, self.front], self.root
        )
        self.screen = bpy.data.meshes.new("screen")
        self.screen_material = self.screen_material_nodes()
        self.screen_object = make_mesh_object(
            "screen", self.screen, [self.screen_material], self.root
        )
        self.bump_root = make_empty("bump", self.root)
        self.build_bump()
        self.punch = primitive("cylinder", "punch", black_glass(), self.root,
                               scale=(0.022, 0.022, 0.002), rotation=(90, 0, 0),
                               vertices=32)
        self.buttons = [
            box("button", self.frame, (0.014, 0.05, length), self.root, bevel=0.006)
            for length in (0.26, 0.13)
        ]
        self.dims = None

    def screen_material_nodes(self):
        material = principled(
            "screen", BLACK, Roughness=0.05, Specular_IOR_Level=0.8,
            Emission_Strength=0.95,
        )
        tree = material.node_tree
        textures = []
        for name in ("phone", "tablet"):
            node = tree.nodes.new("ShaderNodeTexImage")
            node.image = bpy.data.images.load(str(OUT / f"{name}{SUFFIX}.mp4"))
            node.image.source = "MOVIE"
            node.image_user.frame_start = 1
            node.image_user.frame_duration = FPS * DURATION
            node.image_user.use_auto_refresh = True
            node.interpolation = "Cubic"
            textures.append(node)
        blend = tree.nodes.new("ShaderNodeMix")
        blend.data_type = "RGBA"
        tree.links.new(textures[0].outputs["Color"], blend.inputs["A"])
        tree.links.new(textures[1].outputs["Color"], blend.inputs["B"])
        principled_node = tree.nodes["Principled BSDF"]
        tree.links.new(blend.outputs["Result"], principled_node.inputs["Emission Color"])
        self.blend = blend
        return material

    def build_bump(self):
        mesh = bpy.data.meshes.new("island")
        fill_slab(mesh, 0.22, 0.5, 0.026, 0.11, 0.01)
        island = black_glass()
        make_mesh_object("island", mesh, [self.frame, island, island], self.bump_root)
        lens = principled("lens", BLACK, Roughness=0.03, Specular_IOR_Level=1.0,
                          Coat_Weight=1.0)
        for z in (0.12, -0.04):
            primitive("cylinder", "lens", lens, self.bump_root, (0, 0.016, z),
                      (0.068, 0.068, 0.008), (90, 0, 0), vertices=48)
            primitive("torus", "ring", self.frame, self.bump_root, (0, 0.016, z),
                      rotation=(90, 0, 0), major_radius=0.074, minor_radius=0.008,
                      major_segments=48)
        flash = emissive("flash", srgb("#FFF2DC"), 0.3)
        primitive("cylinder", "flash", flash, self.bump_root, (0, 0.016, -0.17),
                  (0.022, 0.022, 0.006), (90, 0, 0), vertices=24)

    def rebuild(self, time):
        amount = morph(time)
        dims = tuple(round(mix(PHONE[key], TABLET[key], amount), 4) for key in PHONE)
        if dims == self.dims:
            return
        self.dims = dims
        width, height, depth, corner, bezel = dims
        self.body.clear_geometry()
        fill_slab(self.body, width, height, depth, corner, depth * 0.4)
        self.screen.clear_geometry()
        fill_screen(
            self.screen, width - 2 * bezel, height - 2 * bezel,
            max(corner - bezel, 0.02), -depth / 2 - 0.002,
        )
        self.bump_root.location = (width / 2 - 0.2, depth / 2, height / 2 - 0.33)
        self.punch.location = (0, -depth / 2 - 0.004, height / 2 - bezel - 0.05)
        self.punch.hide_render = amount > 0.2
        for button, z in zip(self.buttons, (0.42, 0.08)):
            button.location = (width / 2 + 0.004, 0, z)
        scale = 1 - ramp(amount, 0.0, 0.45)
        self.bump_root.scale = (scale,) * 3
        self.bump_root.hide_render = scale < 0.01
        for child in self.bump_root.children:
            child.hide_render = scale < 0.01

    def update(self, time):
        self.rebuild(time)
        self.blend.inputs["Factor"].default_value = screen_mix(time)
        self.screen_material.node_tree.nodes["Principled BSDF"].inputs[
            "Emission Strength"
        ].default_value = mix(0.95, 0.8, darkness(time))
        self.root.hide_render = device_scale(time) < 0.01


class Caption:
    def __init__(self, index, body, start, end, x, y, height):
        self.body, self.start, self.end = body, start, end
        self.x, self.y, self.height = x, y, height
        curve = bpy.data.curves.new(f"caption{index}", "FONT")
        curve.body = body
        curve.font = bpy.data.fonts.load(FONTS["bold" if height > 0.06 else "regular"])
        curve.align_x, curve.align_y = "CENTER", "CENTER"
        self.material = bpy.data.materials.new(f"caption{index}")
        self.material.use_nodes = True
        tree = self.material.node_tree
        tree.nodes.clear()
        self.emission = tree.nodes.new("ShaderNodeEmission")
        clear = tree.nodes.new("ShaderNodeBsdfTransparent")
        self.fade = tree.nodes.new("ShaderNodeMixShader")
        output = tree.nodes.new("ShaderNodeOutputMaterial")
        tree.links.new(clear.outputs[0], self.fade.inputs[1])
        tree.links.new(self.emission.outputs[0], self.fade.inputs[2])
        tree.links.new(self.fade.outputs[0], output.inputs[0])
        curve.materials.append(self.material)
        self.object = link_object(bpy.data.objects.new(f"caption{index}", curve))
        self.object.rotation_mode = "QUATERNION"

    def visible(self, time):
        return self.start <= time <= self.end

    def place(self, time, camera):
        rise = (1 - ramp(time, self.start, self.start + 0.8)) * 0.03
        location, view_height = anchor(camera, CAPTION_GAP, self.x, self.y - rise)
        self.object.location = location
        self.object.rotation_quaternion = camera[1]
        self.object.scale = (view_height * self.height,) * 3

    def update(self, time):
        alpha = pulse(time, self.start, self.end, 0.7)
        self.object.hide_render = alpha <= 0.001 or not CAPTIONS_VISIBLE
        self.fade.inputs[0].default_value = alpha
        color = mix(INK[:3], (0.96, 0.94, 0.9), darkness(time))
        self.emission.inputs["Color"].default_value = (*color, 1)


def build_world_and_wall():
    scene = bpy.context.scene
    scene.world = bpy.data.worlds.new("world")
    scene.world.use_nodes = True
    wall_material = principled("wall", (0.9, 0.9, 0.9, 1), Roughness=0.95)
    bpy.ops.mesh.primitive_plane_add(size=90, rotation=(math.pi / 2, 0, 0))
    wall = bpy.context.object
    wall.location = (0, 9, 0)
    wall.data.materials.append(wall_material)
    return scene.world.node_tree.nodes["Background"], wall_material.node_tree.nodes[
        "Principled BSDF"
    ]


def build_lights():
    lights = []
    for name, position, size, bright, dim in LIGHT_RIG:
        data = bpy.data.lights.new(name, "AREA")
        data.shape, data.size, data.size_y = "RECTANGLE", size[0], size[1]
        obj = link_object(bpy.data.objects.new(name, data))
        obj.location = position
        obj.rotation_euler = (-Vector(position)).to_track_quat("-Z", "Y").to_euler()
        lights.append((data, bright, dim))
    return lights


def build_camera():
    data = bpy.data.cameras.new("camera")
    data.sensor_width = 36
    data.dof.use_dof = True
    data.dof.aperture_fstop = 4.0
    data.clip_start, data.clip_end = 0.5, 200
    obj = link_object(bpy.data.objects.new("camera", data))
    obj.rotation_mode = "QUATERNION"
    bpy.context.scene.camera = obj
    return obj


def configure_render(preview):
    scene = bpy.context.scene
    scene.render.engine = "BLENDER_EEVEE"
    scene.render.resolution_x = HEIGHT * 16 // 9
    scene.render.resolution_y = HEIGHT
    scene.render.resolution_percentage = 50 if preview else 100
    scene.render.fps = FPS
    scene.frame_start, scene.frame_end = 1, FPS * DURATION
    scene.view_settings.view_transform = "Standard"
    scene.render.use_motion_blur = not preview
    scene.render.motion_blur_shutter = 0.5 if FPS > 30 else 0.4
    scene.eevee.use_raytracing = True
    scene.eevee.taa_render_samples = 12 if preview else SAMPLES
    scene.render.image_settings.file_format = "JPEG" if EXTENSION == "jpg" else "PNG"
    scene.render.image_settings.quality = 97
    scene.render.image_settings.color_mode = "RGB"


class Show:
    def __init__(self, preview):
        configure_render(preview)
        self.device = Device()
        self.last_turn = None
        self.camera = build_camera()
        self.background, self.wall = build_world_and_wall()
        self.lights = build_lights()
        self.captions = [
            Caption(index, *caption) for index, caption in enumerate(CAPTIONS)
        ]
        self.props = build_props()

    def pose(self, time):
        position, quaternion = device_pose(time)
        if self.last_turn and self.last_turn.dot(quaternion) < 0:
            quaternion.negate()
        self.last_turn = quaternion.copy()
        self.device.root.location = position
        self.device.root.rotation_mode = "QUATERNION"
        self.device.root.rotation_quaternion = quaternion
        self.device.root.scale = (max(device_scale(time), 0.001),) * 3
        camera = camera_pose(time)
        self.camera.location, self.camera.rotation_quaternion = camera[:2]
        self.camera.data.lens = camera[3]
        self.camera.data.shift_x = camera[4]
        self.camera.data.dof.focus_distance = camera[2]
        for caption in self.captions:
            if caption.visible(time):
                caption.place(time, camera)
        for prop in self.props:
            prop.pose(time)

    def bake(self, frames):
        for frame in frames:
            self.pose((frame - 1) / FPS)
            self.keyframe_all(frame, (frame - 1) / FPS)

    def keyframe_all(self, frame, time):
        targets = [self.device.root, self.camera]
        targets += [caption.object for caption in self.captions]
        targets += [obj for prop in self.props if prop.active(time)
                    for obj in prop.moving]
        for obj in targets:
            channels = ["location", "scale"]
            channels.append(
                "rotation_quaternion" if obj.rotation_mode == "QUATERNION"
                else "rotation_euler"
            )
            for channel in channels:
                obj.keyframe_insert(channel, frame=frame)
        data = self.camera.data
        for channel in ("lens", "shift_x"):
            data.keyframe_insert(channel, frame=frame)
        data.dof.keyframe_insert("focus_distance", frame=frame)

    def dynamic(self, time):
        amount = darkness(time)
        color = wall_track(time)
        self.wall.inputs["Base Color"].default_value = (*color, 1)
        self.background.inputs["Color"].default_value = (*color, 1)
        self.background.inputs["Strength"].default_value = mix(0.9, 0.12, amount)
        finale = ramp(time, 52.6, 54.0)
        for data, bright, dim in self.lights:
            data.energy = mix(mix(bright, dim, amount), bright * 1.1, finale)
        self.device.update(time)
        for caption in self.captions:
            caption.update(time)
        for prop in self.props:
            prop.update(time)

    def render(self, frame, path):
        bpy.context.scene.frame_set(frame)
        self.dynamic((frame - 1) / FPS)
        bpy.context.scene.render.filepath = str(path)
        bpy.ops.render.render(write_still=True)


def main():
    arguments = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    preview = "--preview" in arguments
    bpy.ops.wm.read_factory_settings(use_empty=True)
    show = Show(preview and "--final" not in arguments)
    if preview:
        times = [float(value) for value in arguments[arguments.index("--preview") + 1:] if value[0].isdigit()]
        for seconds in times:
            frame = round(seconds * FPS) + 1
            show.bake([frame - 1, frame, frame + 1])
            show.render(frame, OUT / "preview" / f"{seconds:05.1f}.png")
        return
    first, last = (int(value) for value in arguments[:2]) if arguments else (1, FPS * DURATION)
    FRAMES.mkdir(parents=True, exist_ok=True)
    show.bake(range(max(first - 1, 1), last + 2))
    for frame in range(first, last + 1):
        path = FRAMES / f"{frame:05d}.{EXTENSION}"
        if not path.exists():
            show.render(frame, path)


if __name__ == "__main__":
    main()
