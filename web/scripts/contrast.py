#!/usr/bin/env python3
"""
WCAG 2.1 contrast auditor for sunset-paper-ui `theme.css`.

Usage:
  python scripts/contrast.py                  # checks assets/theme.css next to this script
  python scripts/contrast.py path/to/app.css  # checks a customized theme stylesheet
"""

from __future__ import annotations

import pathlib
import re
import sys

RGBA = tuple[float, float, float, float]
AA_TEXT = 4.5


def extract_block(css: str, selector: str) -> dict[str, str]:
    pattern = re.compile(rf"(?:^|\n){re.escape(selector)}\s*\{{([^}}]*)\}}", re.MULTILINE)
    m = pattern.search(css)
    if not m:
        raise ValueError(f"Could not find `{selector} {{ ... }}` block in CSS")
    body = re.sub(r"/\*.*?\*/", "", m.group(1), flags=re.DOTALL)
    tokens: dict[str, str] = {}
    for match in re.finditer(r"--([\w-]+)\s*:\s*([^;]+);", body):
        tokens[match.group(1)] = match.group(2).strip()
    return tokens


def parse_color(value: str) -> RGBA:
    value = value.strip()
    m_hex = re.fullmatch(r"#([0-9a-fA-F]{6})", value)
    if m_hex:
        n = int(m_hex.group(1), 16)
        return ((n >> 16) & 255, (n >> 8) & 255, n & 255, 1.0)
    m_hex3 = re.fullmatch(r"#([0-9a-fA-F]{3})", value)
    if m_hex3:
        h = m_hex3.group(1)
        return (int(h[0] * 2, 16), int(h[1] * 2, 16), int(h[2] * 2, 16), 1.0)
    m_rgb = re.fullmatch(r"rgb\(\s*(\d+)\s+(\d+)\s+(\d+)(?:\s*/\s*([\d.]+%?))?\s*\)", value)
    if m_rgb:
        alpha_raw = m_rgb.group(4)
        if alpha_raw is None:
            alpha = 1.0
        elif alpha_raw.endswith("%"):
            alpha = float(alpha_raw[:-1]) / 100.0
        else:
            alpha = float(alpha_raw)
        return (float(m_rgb.group(1)), float(m_rgb.group(2)), float(m_rgb.group(3)), alpha)
    raise ValueError(f"Unsupported color syntax: {value!r}")


def composite_over(top: RGBA, base: RGBA) -> RGBA:
    a = top[3]
    return (
        top[0] * a + base[0] * (1.0 - a),
        top[1] * a + base[1] * (1.0 - a),
        top[2] * a + base[2] * (1.0 - a),
        1.0,
    )


def relative_luminance(rgb: RGBA) -> float:
    def lin(c: float) -> float:
        s = c / 255.0
        return s / 12.92 if s <= 0.04045 else ((s + 0.055) / 1.055) ** 2.4

    return 0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])


def contrast_ratio(fg: str, bg: str, under: str = "#ffffff", bg_alpha: float | None = None) -> float:
    under_rgba = parse_color(under)
    bg_rgba = parse_color(bg)
    if bg_alpha is not None:
        bg_rgba = (bg_rgba[0], bg_rgba[1], bg_rgba[2], bg_alpha)
    resolved_bg = composite_over(bg_rgba, under_rgba)
    resolved_fg = composite_over(parse_color(fg), resolved_bg)
    l1, l2 = sorted((relative_luminance(resolved_fg), relative_luminance(resolved_bg)), reverse=True)
    return (l1 + 0.05) / (l2 + 0.05)


def check_theme(
    name: str,
    t: dict[str, str],
    sun_stops: dict[str, str],
    on_sun: str,
) -> list[tuple[str, float, float, bool]]:
    results: list[tuple[str, float, float, bool]] = []

    def rec(label: str, ratio: float, threshold: float = AA_TEXT) -> None:
        results.append((f"[{name}] {label}", ratio, threshold, ratio >= threshold))

    for surf_name in ("background", "card", "sunken", "popover"):
        surf = t[surf_name]
        rec(f"foreground on {surf_name}", contrast_ratio(t["foreground"], surf))
        rec(f"ink-2 on {surf_name}", contrast_ratio(t["ink-2"], surf))
        rec(f"muted-foreground on {surf_name}", contrast_ratio(t["muted-foreground"], surf))

    input_surf = t["card"] if name == "light" else t["sunken"]
    rec("faint placeholder on input surface", contrast_ratio(t["faint"], input_surf))

    for status in ("ok", "warn", "err"):
        rec(f"{status} on {status}-soft", contrast_ratio(t[status], t[f"{status}-soft"], under=t["card"]))
        rec(f"{status} on card", contrast_ratio(t[status], t["card"]))

    rec("brand link on card", contrast_ratio(t["brand"], t["card"]))
    rec("brand link on background", contrast_ratio(t["brand"], t["background"]))

    rec("primary-foreground on primary", contrast_ratio(t["primary-foreground"], t["primary"]))
    dest_fg = "#ffffff" if name == "light" else on_sun
    rec("destructive button label", contrast_ratio(dest_fg, t["destructive"]))
    rec("code-ink on code", contrast_ratio(t["code-ink"], t["code"]))
    for tok in ("code-str", "code-key", "code-kw", "code-flag"):
        if tok in t:
            rec(f"{tok} on code", contrast_ratio(t[tok], t["code"]))

    cta_stops = re.findall(r"#[0-9a-fA-F]{6}", t.get("gradient-cta", ""))
    for idx, stop in enumerate(cta_stops, 1):
        rec(f"on-sun on gradient-cta stop #{idx} ({stop})", contrast_ratio(on_sun, stop))

    avatar_alphas = [0.25, 0.25, 0.20, 0.15, 0.12] if name == "light" else [0.15, 0.15, 0.15, 0.15, 0.20]
    for i, alpha in enumerate(avatar_alphas, 1):
        av_key = f"avatar-{i}"
        sun_key = f"color-sun-{i}"
        if av_key in t and sun_key in sun_stops:
            rec(
                f"{av_key} on sun-{i}/{int(alpha * 100)}%",
                contrast_ratio(t[av_key], sun_stops[sun_key], under=t["card"], bg_alpha=alpha),
            )

    return results


def main() -> int:
    default_css = pathlib.Path(__file__).resolve().parent.parent / "assets" / "theme.css"
    css_path = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else default_css
    css = css_path.read_text(encoding="utf-8").replace("\r\n", "\n")

    theme_static = extract_block(css, "@theme")
    light = extract_block(css, ":root")
    dark = {**light, **extract_block(css, ".dark")}
    on_sun = theme_static.get("color-on-sun", "#1a1714")

    all_results = check_theme("light", light, theme_static, on_sun) + check_theme("dark", dark, theme_static, on_sun)
    failures = [r for r in all_results if not r[3]]

    for label, ratio, threshold, ok in all_results:
        mark = "PASS" if ok else "FAIL"
        print(f"  {mark}  {ratio:5.2f}:1 (>= {threshold:.1f})  {label}")

    print(f"\nChecked {len(all_results)} contrast pairs in {css_path.name}: {len(all_results) - len(failures)} passed, {len(failures)} failed.")
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
