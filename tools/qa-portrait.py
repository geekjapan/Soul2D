"""Draw an original, deterministic portrait with no external artwork."""
import math
from PIL import Image, ImageDraw


def illustration(path):
    scale = 4
    canvas = Image.new("RGBA", (1024 * scale,) * 2)
    d = ImageDraw.Draw(canvas)
    line, root, violet, blue = "#252349", "#35305f", "#564795", "#8674d4"
    cream, light, ink = "#fff8da", "#8debd9", "#412b46"

    def xy(x, y):
        return round(scale * x), round(scale * y)

    def oval(x, y, rx, ry, color, outline=None, width=4):
        d.ellipse([xy(x-rx, y-ry), xy(x+rx, y+ry)], color, outline, width * scale)

    def curve(start, *controls, fill=None, edge=None, width=5):
        points = [xy(*start)]
        x, y = start
        for a, b, c, e, u, v in controls:
            for step in range(1, 49):
                t = step/48
                s = 1-t
                points.append(xy(s**3*x+3*s*s*t*a+3*s*t*t*c+t**3*u,
                                 s**3*y+3*s*s*t*b+3*s*t*t*e+t**3*v))
            x, y = u, v
        if fill:
            d.polygon(points, fill)
        if edge:
            d.line(points, edge, width*scale, joint="curve")

    def star(x, y, r, color):
        d.polygon([xy(x+math.cos(k*math.pi/4)*r*(.32 if k%2 else .8),
                      y+math.sin(k*math.pi/4)*r*(.32 if k%2 else 1)) for k in range(8)], color)

    # The headset, hair and eyes have distinct contours at the small preview size.
    oval(512, 425, 379, 391, line)
    oval(512, 425, 365, 377, light)
    oval(512, 435, 356, 374, root)
    for mirror in (False, True):
        if mirror:
            canvas = canvas.transpose(Image.Transpose.FLIP_LEFT_RIGHT)
            d = ImageDraw.Draw(canvas)
        curve((340, 136), (98, 181, 163, 549, 91, 712), (70, 777, 39, 786, 28, 798),
              (210, 833, 351, 781, 426, 655), (497, 485, 472, 152, 340, 136), fill=violet, edge=line, width=9)
        curve((193, 481), (214, 727, 127, 764, 88, 783), (185, 779, 289, 705, 288, 564), fill=root)
        curve((237, 658), (182, 762, 163, 773, 145, 780), (228, 768, 323, 709, 314, 657), fill=blue)
    canvas = canvas.transpose(Image.Transpose.FLIP_LEFT_RIGHT)
    d = ImageDraw.Draw(canvas)
    curve((68, 1024), (97, 805, 237, 838, 419, 758), (480, 728, 550, 728, 605, 758),
          (774, 838, 937, 811, 956, 1024), fill=root, edge=line, width=10)
    curve((427, 688), (441, 762, 448, 797, 384, 834), (422, 936, 602, 936, 640, 834),
          (576, 797, 583, 762, 597, 688), fill="#ffd3be", edge=ink)
    curve((430, 701), (437, 758, 440, 765, 430, 790), (496, 828, 575, 809, 591, 745),
          (581, 709, 581, 713, 580, 701), fill="#ef9f9d")
    for a, b in [(0, 1), (1024, -1)]:
        u = lambda x: a+b*x
        curve((u(75), 1024), (u(100), 895, u(162), 835, u(343), 796),
              (u(358), 882, u(431), 942, 512, 1024), fill=violet, edge=line, width=7)
        curve((u(132), 994), (u(163), 902, u(251), 872, u(332), 856), edge=blue, width=12)
        curve((u(387), 762), (u(420), 839, u(467), 873, 512, 889),
              (u(483), 962, u(423), 973, u(414), 980), (u(325), 917, u(304), 811, u(312), 798),
              (u(355), 787, u(372), 766, u(387), 762), fill=cream, edge=line, width=6)
    oval(512, 921, 46, 46, "#f1a648", line, 6)
    oval(512, 921, 33, 33, "#267888", light)
    star(512, 921, 25, cream)
    oval(512, 433, 296, 316, "#ffe5ce", ink, 8)
    curve((222, 448), (197, 171, 263, 161, 512, 107), (744, 148, 826, 241, 805, 449),
          (753, 278, 683, 378, 590, 277), (610, 327, 542, 367, 478, 373),
          (516, 327, 473, 328, 429, 297), (394, 346, 298, 316, 222, 448), fill="#f4b4aa")
    for x, sign in [(372, -1), (652, 1)]:
        oval(x+46*sign, 572, 58, 19, "#ffb7ac")
        for offset in (-18, 0, 18):
            cx = x+46*sign+offset
            d.line([xy(cx-4, 576), xy(cx+4, 565)], "#df8795", 3*scale)
        curve((x-62, 385-7*sign), (x-37, 364, x+35, 364, x+62, 385+7*sign), edge=ink, width=10)
        oval(x, 476, 79, 56, "#fffdf8")
        oval(x, 471, 51, 59, "#1e525f", ink, 5)
        oval(x, 485, 43, 39, "#38aeaa")
        oval(x, 497, 34, 24, "#89edd0")
        oval(x, 462, 23, 37, line)
        star(x, 495, 14, cream)
        oval(x-21, 444, 14, 15, "#ffffff")
        oval(x+25, 467, 8, 8, "#ffffff")
        curve((x-81*sign, 472), (x-56*sign, 402, x+50*sign, 394, x+81*sign, 460), edge=ink, width=13)
        d.polygon([xy(x+66*sign, 438), xy(x+99*sign, 420), xy(x+81*sign, 476)], ink)
        curve((x+73*sign, 498), (x+66*sign, 519, x+43*sign, 530, x+29*sign, 530), edge=ink, width=4)
    curve((507, 575), (517, 573, 521, 572, 519, 579), edge="#c87a72", width=4)
    curve((452, 648), (479, 678, 548, 678, 572, 648), edge=ink, width=7)
    curve((167, 379), (99, 15, 871, -119, 865, 380), (804, 351, 749, 322, 711, 270),
          (695, 310, 661, 335, 611, 337), (643, 299, 611, 257, 608, 245),
          (587, 315, 526, 347, 457, 345), (489, 310, 489, 272, 477, 249),
          (416, 332, 265, 298, 167, 379), fill=violet, edge=line, width=8)
    curve((250, 241), (326, 98, 631, 23, 797, 228), (685, 134, 394, 195, 250, 241), fill=blue)
    for a, b in [(0, 1), (1024, -1)]:
        u = lambda x: a+b*x
        curve((u(261), 253), (u(107), 352, u(148), 688, u(287), 731),
              (u(206), 584, u(252), 363, u(312), 243), fill=violet, edge=line, width=8)
        oval(u(171), 471, 72, 126, line, line)
        oval(u(166), 471, 57, 108, "#236771", "#5cd3c3", 7)
        oval(u(158), 471, 36, 81, line)
        star(u(158), 471, 33, light)
        curve((u(134), 466), (u(127), 266, u(194), 129, u(357), 74), edge=line, width=23)
        curve((u(134), 466), (u(127), 266, u(194), 129, u(357), 74), edge=light, width=9)
    star(745, 248, 53, "#f8bf4e")
    star(745, 248, 35, cream)
    star(796, 305, 20, light)
    star(278, 268, 29, light)
    star(322, 242, 16, cream)
    canvas.resize((1024, 1024), Image.Resampling.LANCZOS).save(path)

def guide():
    return {
        "version": 1,
        "size": [1024, 1024],
        "eyes": [
            dict(rim=[[291, 461], [372, 414], [453, 472], [372, 531]],
                 iris=[372, 471, 51, 59], brow=[[310, 392], [372, 370], [434, 378]]),
            dict(rim=[[571, 472], [652, 414], [733, 461], [652, 531]],
                 iris=[652, 471, 51, 59], brow=[[590, 378], [652, 370], [714, 392]]),
        ],
        "mouth": [[452, 648], [512, 669], [572, 648]],
        "chin": [512, 749],
        "overlays": [
            dict(name="Headset.L", motion="left", outline=[
                [95, 338], [178, 337], [205, 351], [246, 450], [242, 548], [181, 600], [95, 602]]),
            dict(name="Headset.R", motion="right", outline=[
                [929, 338], [846, 337], [819, 351], [778, 450], [782, 548], [843, 600], [929, 602]]),
            dict(name="Bangs", motion="front", outline=[
                [277, 191], [736, 191], [733, 284], [649, 353], [422, 358], [345, 335], [283, 289]])
        ],
        "gloves": dict(left=[838, 886], right=[186, 886], width=96)
    }


if __name__ == "__main__":
    from pathlib import Path
    import json
    import sys

    folder = Path(sys.argv[1])
    folder.mkdir()
    illustration(folder/"iris.png")
    (folder/"guide.json").write_text(json.dumps(guide(), indent=2), encoding="utf-8")
