// Settings of the threat circles, over the map.
import { THREAT_COLORS, type ThreatSettings } from "./threats";

export function ThreatPanel(props: {
  settings: ThreatSettings;
  onChange: (p: Partial<ThreatSettings>) => void;
  /// How many circles there are now.
  count: number;
  /// Beside the line of sight panel.
  beside: boolean;
  onClose: () => void;
}) {
  const { settings: s } = props;
  const box = (key: "red" | "blue" | "detect" | "engage", label: string, title?: string) => (
    <label title={title}>
      <input type="checkbox" checked={s[key]} onChange={(e) => props.onChange({ [key]: e.target.checked })} /> {label}
    </label>
  );
  const dot = (kind: keyof typeof THREAT_COLORS) => <i style={{ background: `rgb(${THREAT_COLORS[kind].join()})` }} />;
  const none = !s.red && !s.blue ? "Choose a side." : !s.detect && !s.engage ? "Choose a range." : null;
  return (
    <div className={`los-panel threat-panel${props.beside ? " beside" : ""}`}>
      <div className="los-head">
        <strong>Threat ranges</strong>
        <button onClick={props.onClose} title="Close and remove the circles">
          ✕
        </button>
      </div>
      <div className="row">
        <span className="label">Side</span>
        {box("red", "Red")}
        {box("blue", "Blue")}
      </div>
      <div className="row">
        <span className="label">Range</span>
        <span className="threat-kinds">
          <span>
            {box("engage", "Max. engagement", "How far missiles and guns reach at most")}
            {dot("engage")}
          </span>
          <span>
            {box("detect", "Detection", "How far radars and crews find targets")}
            {dot("detect")}
          </span>
        </span>
      </div>
      <label className="row" title="Real shots come from closer than the maximum: reduce the circles to what you expect">
        <span className="label">Shown at</span>
        <input type="range" min={10} max={100} step={5} value={s.percent} onChange={(e) => props.onChange({ percent: Number(e.target.value) })} />
        <span className="threat-percent">{s.percent}%</span>
      </label>
      <p className="note small">
        {none ?? `${props.count} ${props.count === 1 ? "circle" : "circles"}. `}
        {!none && "Air defences and ships; hills and forests are not taken into account."}
      </p>
    </div>
  );
}
