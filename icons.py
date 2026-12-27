"""Crisp native-DPI vector icons (live QIconEngine) for TryvogaWidget."""

from __future__ import annotations

from typing import Callable

from PyQt6.QtCore import QPointF, QRect, QRectF, QSize, Qt
from PyQt6.QtGui import QColor, QIcon, QIconEngine, QPainter, QPen, QPixmap, QPolygonF

DrawFn = Callable[[QPainter, float, float, float, QColor, float], None]


def draw_crosshair(p: QPainter, cx: float, cy: float, s: float, col: QColor, sw: float = 1.45) -> None:
    p.save()
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(QPen(col, sw, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap))
    p.setBrush(Qt.BrushStyle.NoBrush)
    r = s * 0.27
    p.drawEllipse(QPointF(cx, cy), r, r)
    p.drawLine(QPointF(cx - s * 0.45, cy), QPointF(cx - r, cy))
    p.drawLine(QPointF(cx + r, cy), QPointF(cx + s * 0.45, cy))
    p.drawLine(QPointF(cx, cy - s * 0.45), QPointF(cx, cy - r))
    p.drawLine(QPointF(cx, cy + r), QPointF(cx, cy + s * 0.45))
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(col)
    r_dot = sw * 0.65
    p.drawEllipse(QPointF(cx, cy), r_dot, r_dot)
    p.restore()


def draw_refresh(p: QPainter, cx: float, cy: float, s: float, col: QColor, sw: float = 1.45) -> None:
    p.save()
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(QPen(col, sw, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap, Qt.PenJoinStyle.RoundJoin))
    p.setBrush(Qt.BrushStyle.NoBrush)
    r = s * 0.34
    p.drawArc(QRectF(cx - r, cy - r, 2 * r, 2 * r), 45 * 16, 275 * 16)
    ax, ay = cx + r * 0.7071, cy - r * 0.7071
    head = QPolygonF(
        [
            QPointF(ax, ay - s * 0.17),
            QPointF(ax, ay),
            QPointF(ax - s * 0.17, ay),
        ]
    )
    p.drawPolyline(head)
    p.restore()


def draw_sliders(p: QPainter, cx: float, cy: float, s: float, col: QColor, sw: float = 1.45) -> None:
    p.save()
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(QPen(col, sw * 0.9, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap))
    for dy, kx in ((-0.28, -0.15), (0.0, 0.17), (0.28, -0.05)):
        y = cy + dy * s
        p.drawLine(QPointF(cx - s * 0.39, y), QPointF(cx + s * 0.39, y))
        p.setBrush(col)
        p.drawEllipse(QPointF(cx + kx * s, y), s * 0.115, s * 0.115)
    p.restore()


def draw_close(p: QPainter, cx: float, cy: float, s: float, col: QColor, sw: float = 1.5) -> None:
    p.save()
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(QPen(col, sw, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap))
    r = s * 0.27
    p.drawLine(QPointF(cx - r, cy - r), QPointF(cx + r, cy + r))
    p.drawLine(QPointF(cx + r, cy - r), QPointF(cx - r, cy + r))
    p.restore()


def draw_plus(p: QPainter, cx: float, cy: float, s: float, col: QColor, sw: float = 1.5) -> None:
    p.save()
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(QPen(col, sw, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap))
    r = s * 0.30
    p.drawLine(QPointF(cx - r, cy), QPointF(cx + r, cy))
    p.drawLine(QPointF(cx, cy - r), QPointF(cx, cy + r))
    p.restore()


def draw_minus(p: QPainter, cx: float, cy: float, s: float, col: QColor, sw: float = 1.5) -> None:
    p.save()
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(QPen(col, sw, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap))
    r = s * 0.30
    p.drawLine(QPointF(cx - r, cy), QPointF(cx + r, cy))
    p.restore()


def draw_chevron_left(p: QPainter, cx: float, cy: float, s: float, col: QColor, sw: float = 1.5) -> None:
    p.save()
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(QPen(col, sw, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap, Qt.PenJoinStyle.RoundJoin))
    p.setBrush(Qt.BrushStyle.NoBrush)
    p.drawPolyline(
        QPolygonF(
            [
                QPointF(cx + s * 0.13, cy - s * 0.26),
                QPointF(cx - s * 0.12, cy),
                QPointF(cx + s * 0.13, cy + s * 0.26),
            ]
        )
    )
    p.restore()


def draw_chevron_right(p: QPainter, cx: float, cy: float, s: float, col: QColor, sw: float = 1.5) -> None:
    p.save()
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(QPen(col, sw, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap, Qt.PenJoinStyle.RoundJoin))
    p.setBrush(Qt.BrushStyle.NoBrush)
    p.drawPolyline(
        QPolygonF(
            [
                QPointF(cx - s * 0.13, cy - s * 0.26),
                QPointF(cx + s * 0.12, cy),
                QPointF(cx - s * 0.13, cy + s * 0.26),
            ]
        )
    )
    p.restore()


class _VectorIconEngine(QIconEngine):
    """Renders vector icons live at exact target physical pixels for any display DPR."""

    def __init__(self, draw_fn: DrawFn, color: QColor, stroke_width: float = 1.45) -> None:
        super().__init__()
        self._draw_fn = draw_fn
        self._color = QColor(color)
        self._sw = float(stroke_width)

    def paint(self, painter: QPainter, rect: QRect, mode: QIcon.Mode, state: QIcon.State) -> None:
        col = QColor(self._color)
        if mode == QIcon.Mode.Disabled:
            col.setAlpha(round(col.alpha() * 0.45))
        rf = QRectF(rect)
        s = min(rf.width(), rf.height()) * 0.90
        self._draw_fn(painter, rf.center().x(), rf.center().y(), s, col, self._sw)

    def scaledPixmap(self, size: QSize, mode: QIcon.Mode, state: QIcon.State, scale: float) -> QPixmap:
        dpr = max(1.0, float(scale))
        w = max(1, size.width())
        h = max(1, size.height())
        pm = QPixmap(w, h)
        pm.fill(Qt.GlobalColor.transparent)
        col = QColor(self._color)
        if mode == QIcon.Mode.Disabled:
            col.setAlpha(round(col.alpha() * 0.45))
        p = QPainter(pm)
        p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
        s = min(w, h) * 0.90
        self._draw_fn(p, w / 2.0, h / 2.0, s, col, self._sw * dpr)
        p.end()
        pm.setDevicePixelRatio(dpr)
        return pm

    def pixmap(self, size: QSize, mode: QIcon.Mode, state: QIcon.State) -> QPixmap:
        return self.scaledPixmap(size, mode, state, 1.0)

    def clone(self) -> QIconEngine:
        return _VectorIconEngine(self._draw_fn, self._color, self._sw)


def make_icon(
    draw_fn: DrawFn,
    color: QColor | str,
    size: int = 16,
    scale: int = 2,
    stroke_width: float = 1.45,
) -> QIcon:
    """Create a crisp HiDPI vector QIcon. `size`/`scale` kept for compatibility."""
    col = QColor(color) if isinstance(color, str) else color
    return QIcon(_VectorIconEngine(draw_fn, col, stroke_width))
