"""Crisp monochrome vector line icons (1.45px stroke) for TryvogaWidget."""

from __future__ import annotations

from typing import Callable

from PyQt6.QtCore import QPointF, QRectF, Qt
from PyQt6.QtGui import QColor, QIcon, QPainter, QPen, QPixmap

DrawFn = Callable[[QPainter, float, float, float, QColor, float], None]


def draw_crosshair(p: QPainter, cx: float, cy: float, s: float, col: QColor, sw: float = 1.45) -> None:
    p.save()
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(QPen(col, sw, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap))
    p.setBrush(Qt.BrushStyle.NoBrush)
    r = s * 0.28
    p.drawEllipse(QPointF(cx, cy), r, r)
    p.drawLine(QPointF(cx - s * 0.44, cy), QPointF(cx - r * 0.65, cy))
    p.drawLine(QPointF(cx + r * 0.65, cy), QPointF(cx + s * 0.44, cy))
    p.drawLine(QPointF(cx, cy - s * 0.44), QPointF(cx, cy - r * 0.65))
    p.drawLine(QPointF(cx, cy + r * 0.65), QPointF(cx, cy + s * 0.44))
    p.restore()


def draw_refresh(p: QPainter, cx: float, cy: float, s: float, col: QColor, sw: float = 1.45) -> None:
    p.save()
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(QPen(col, sw, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap, Qt.PenJoinStyle.RoundJoin))
    p.setBrush(Qt.BrushStyle.NoBrush)
    r = s * 0.36
    p.drawArc(QRectF(cx - r, cy - r, 2 * r, 2 * r), 40 * 16, 275 * 16)
    ax, ay = cx + r * 0.78, cy - r * 0.62
    p.drawLine(QPointF(ax, ay - s * 0.16), QPointF(ax, ay + s * 0.06))
    p.drawLine(QPointF(ax - s * 0.18, ay + s * 0.06), QPointF(ax, ay + s * 0.06))
    p.restore()


def draw_sliders(p: QPainter, cx: float, cy: float, s: float, col: QColor, sw: float = 1.45) -> None:
    p.save()
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(QPen(col, sw, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap))
    for dy, kx in ((-0.26, -0.14), (0.0, 0.18), (0.26, -0.04)):
        y = cy + dy * s
        p.drawLine(QPointF(cx - s * 0.38, y), QPointF(cx + s * 0.38, y))
        p.setBrush(col)
        p.drawEllipse(QPointF(cx + kx * s, y), s * 0.10, s * 0.10)
    p.restore()


def draw_close(p: QPainter, cx: float, cy: float, s: float, col: QColor, sw: float = 1.5) -> None:
    p.save()
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(QPen(col, sw, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap))
    r = s * 0.25
    p.drawLine(QPointF(cx - r, cy - r), QPointF(cx + r, cy + r))
    p.drawLine(QPointF(cx + r, cy - r), QPointF(cx - r, cy + r))
    p.restore()


def make_icon(draw_fn: DrawFn, color: QColor | str, size: int = 16, scale: int = 2) -> QIcon:
    col = QColor(color) if isinstance(color, str) else color
    px = size * scale
    pm = QPixmap(px, px)
    pm.fill(Qt.GlobalColor.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    draw_fn(p, px / 2.0, px / 2.0, px * 0.88, col, 1.45 * scale)
    p.end()
    pm.setDevicePixelRatio(float(scale))
    return QIcon(pm)
