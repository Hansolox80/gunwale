import { useI18n } from "../lib/i18n";

export function Proof() {
  const { proof } = useI18n().t;
  return (
    <ul aria-label={proof.label} className="wrap scene-proof">
      {[proof.memory, proof.saver, proof.telemetry, proof.languages].map(({ value, text }) => (
        <li key={value}>
          <strong className="font-mono text-[clamp(1.1875rem,1rem+0.9vw,1.75rem)] leading-tight font-medium tracking-[-0.03em]">
            {value}
          </strong>
          <span className="text-sm text-soft">{text}</span>
        </li>
      ))}
    </ul>
  );
}
