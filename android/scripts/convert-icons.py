import pathlib
import sys
import xml.etree.ElementTree as ET

source, target = map(pathlib.Path, sys.argv[1:])


def paths(node, inherited):
    style = dict(
        part.split(":", 1) for part in node.get("style", "").split(";") if ":" in part
    )
    attrs = {**inherited, **node.attrib, **style}
    if node.tag.endswith("path") and attrs.get("fill") != "none":
        yield attrs["d"], attrs.get("fill-rule") == "evenodd"
    for child in node:
        yield from paths(child, {k: v for k, v in attrs.items() if k in ("fill", "fill-rule")})


for svg in source.glob("*.svg"):
    root = ET.parse(svg).getroot()
    _, _, width, height = root.get("viewBox").split()
    body = "".join(
        f'    <path android:fillColor="#FFFFFFFF" android:pathData="{d}"'
        + (' android:fillType="evenOdd"' if even else "")
        + " />\n"
        for d, even in paths(root, {})
    )
    name = "ic_" + svg.stem.replace("-", "_")
    (target / f"{name}.xml").write_text(
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        '    android:width="24dp" android:height="24dp"\n'
        f'    android:viewportWidth="{width}" android:viewportHeight="{height}">\n'
        f"{body}</vector>\n"
    )
