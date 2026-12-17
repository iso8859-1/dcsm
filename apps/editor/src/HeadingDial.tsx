// A compass dial for a heading, as in the DCS editor: north up, clockwise.
// Dragging turns the pointer; letting go applies the heading (one edit).
import { useRef, useState } from "react";

const SIZE = 64;
const C = SIZE / 2;
const R = C - 4;

/// Degrees clockwise from north of the point (x, y) relative to the centre.
const angleOf = (x: number, y: number) => ((Math.atan2(x, -y) * 180) / Math.PI + 360) % 360;

export function HeadingDial(props: { value: number; onChange: (deg: number) => void; disabled?: boolean }) {
  const ref = useRef<SVGSVGElement>(null);
  // The heading while dragging.
  const [live, setLive] = useState<number | null>(null);
  const shown = live ?? props.value;

  const at = (e: React.PointerEvent) => {
    const r = ref.current!.getBoundingClientRect();
    const deg = angleOf(e.clientX - r.left - C, e.clientY - r.top - C);
    const step = e.shiftKey ? 15 : 1;
    return (Math.round(deg / step) * step) % 360;
  };

  const rad = (shown * Math.PI) / 180;
  const tip = [C + Math.sin(rad) * R, C - Math.cos(rad) * R];
  const ticks = Array.from({ length: 36 }, (_, i) => i * 10);
  return (
    <svg
      ref={ref}
      className="heading-dial"
      width={SIZE}
      height={SIZE}
      aria-label={`Heading ${Math.round(shown)}°`}
      style={{ cursor: props.disabled ? "default" : "pointer", opacity: props.disabled ? 0.5 : 1 }}
      onPointerDown={(e) => {
        if (props.disabled) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        setLive(at(e));
      }}
      onPointerMove={(e) => live != null && setLive(at(e))}
      onPointerUp={(e) => {
        if (live == null) return;
        const deg = at(e);
        setLive(null);
        if (Math.round(deg) !== Math.round(props.value)) props.onChange(deg);
      }}
      onPointerCancel={() => setLive(null)}
    >
      <title>Drag to turn (Shift: 15° steps)</title>
      <circle cx={C} cy={C} r={R} fill="#fff" stroke="#9aa4ae" />
      {ticks.map((t) => {
        const a = (t * Math.PI) / 180;
        const len = t % 90 === 0 ? 6 : t % 30 === 0 ? 4 : 2;
        return (
          <line
            key={t}
            x1={C + Math.sin(a) * R}
            y1={C - Math.cos(a) * R}
            x2={C + Math.sin(a) * (R - len)}
            y2={C - Math.cos(a) * (R - len)}
            stroke="#7b8590"
          />
        );
      })}
      <text x={C} y={14} textAnchor="middle" fontSize="8" fontWeight="700" fill="#c0392b">
        N
      </text>
      <line x1={C} y1={C} x2={tip[0]} y2={tip[1]} stroke={live != null ? "#c9a800" : "#2b6fd6"} strokeWidth={2.5} strokeLinecap="round" />
      <circle cx={C} cy={C} r={3} fill="#2b6fd6" />
    </svg>
  );
}
