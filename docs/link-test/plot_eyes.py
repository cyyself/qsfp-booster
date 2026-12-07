#!/usr/bin/env python3
"""Plot the IBERT 2D statistical eye scans in data/ (Vivado eye-scan CSVs).

Row 1: the external path (DAC cables through the qsfp-booster).
Row 2: the same receiver in the FPGA's internal near-end PMA loopback (best case).

    python3 plot_eyes.py            # writes ../images/ibert-eye-25g.png
    python3 plot_eyes.py EXT_DIR PMA_DIR OUT.png
"""
import sys, os
import numpy as np
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.colors import LinearSegmentedColormap, LogNorm

here = os.path.dirname(os.path.abspath(__file__))
if len(sys.argv) == 4:
    ext_dir, pma_dir, out = sys.argv[1:4]
else:
    ext_dir = os.path.join(here, "data", "eye-25g-booster-dac")
    pma_dir = os.path.join(here, "data", "eye-25g-pma-loopback")
    out = os.path.join(here, "..", "images", "ibert-eye-25g.png")

# Reference sequential ramp (blue 100 -> 700); low BER = light, high BER = dark
RAMP = ["#ffffff", "#cce3fd", "#9dc8f7", "#6aabf1", "#338ced", "#2370cd", "#1757ac", "#0e3d7e"]
cmap = LinearSegmentedColormap.from_list("ber", RAMP)
cmap.set_bad("#e6e6e6")          # point not measured
norm = LogNorm(vmin=1e-6, vmax=0.5)
INK, INK2, GRID = "#1f1f1f", "#5c5c5c", "#d9d9d9"

def load(path):
    meta, xs, ys, z, ins = {}, None, [], [], False
    for line in open(path):
        f = [c.strip() for c in line.rstrip("\n").split(",")]
        if f[0] == "Scan Start": ins = True; continue
        if f[0] == "Scan End": break
        if not ins: meta[f[0]] = ",".join(f[1:]); continue
        if xs is None: xs = [int(v) for v in f[1:]]; continue
        ys.append(int(f[0]))
        z.append([float(v) if v else np.nan for v in f[1:]])
    return meta, np.array(xs), np.array(ys), np.array(z)

# column = receiving GT; external link that lands on it
cols = []
for rx in ["QSFP2_L0", "QSFP2_L1", "QSFP2_L2", "QSFP2_L3",
           "QSFP1_L0", "QSFP1_L1", "QSFP1_L2", "QSFP1_L3"]:
    tx = ("QSFP1" if rx.startswith("QSFP2") else "QSFP2") + rx[5:]
    cols.append((rx, tx))

plt.rcParams.update({"font.family": "DejaVu Sans", "font.size": 9})
fig, axes = plt.subplots(2, 8, figsize=(17, 6.6), sharex=True, sharey=True,
                         gridspec_kw={"hspace": 0.38, "wspace": 0.08})
fig.subplots_adjust(top=0.78)
fig.patch.set_facecolor("white")
rows = [("Through DAC + qsfp-booster\n(IBERT defaults, DFE)", ext_dir, "{tx}_to_{rx}.csv"),
        ("Internal near-end PMA loopback\n(same receiver, best case)", pma_dir, "{rx}.csv")]
im = None
for r, (label, d, pat) in enumerate(rows):
    for c, (rx, tx) in enumerate(cols):
        ax = axes[r, c]
        meta, xs, ys, z = load(os.path.join(d, pat.format(tx=tx, rx=rx)))
        keep = ~np.all(np.isnan(z), axis=0)       # drop never-measured edge columns
        xs, z = xs[keep], np.clip(z[:, keep], 1e-6, 0.5)
        ui = xs / 64.0
        im = ax.imshow(z, cmap=cmap, norm=norm, aspect="auto", interpolation="nearest",
                       extent=[ui[0] - 1/64, ui[-1] + 1/64, ys[-1] - 1, ys[0] + 1])
        for s in ax.spines.values(): s.set_color(GRID)
        ax.tick_params(colors=INK2, length=2)
        h, v = float(meta["Horizontal Percentage"]), float(meta["Vertical Percentage"])
        hv = f"H {h:.0f}%  ·  V {v:.0f}%"
        ax.set_title(f"TX {tx} →\nRX {rx}\n{hv}" if r == 0 else hv, color=INK, fontsize=9)
        if c == 0:
            ax.set_ylabel(label + "\n\nvertical offset (codes)", color=INK, fontsize=9)
        ax.set_xticks([-0.25, 0, 0.25]); ax.set_xticklabels(["−¼", "0", "+¼"])
        ax.set_yticks([-100, 0, 100])

cb = fig.colorbar(im, ax=axes, fraction=0.012, pad=0.012)
cb.set_label("BER per point (white = BER ≤ 1e-6, gray = not measured)", color=INK)
cb.ax.tick_params(colors=INK2)
cb.outline.set_edgecolor(GRID)
fig.supxlabel("horizontal offset (UI)", color=INK, fontsize=9, y=0.02)
fig.suptitle("F37X IBERT 2D eye scans at 25.78125 Gb/s, PRBS31 (2026-12-06)",
             x=0.06, y=0.975, ha="left", color=INK, fontsize=12, fontweight="bold")
fig.text(0.06, 0.925, "Horizontal/vertical opening in % of the scan range "
         "(Vivado eye-scan statistics). Columns are the same receiving GT in both rows.",
         color=INK2, fontsize=9)
fig.savefig(out, dpi=120, bbox_inches="tight")
print(os.path.normpath(out))
