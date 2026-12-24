const paths = {
  close: "M6 6l12 12M18 6 6 18",
  check: "M5 12.500 10 17.500 19 7",
  back: "M14.500 6l-6 6 6 6",
  next: "M9.500 6l6 6-6 6",
  down: "M7 10l5 5 5-5",
  search: "M10.500 17.500a7 7 0 1 0 0-14 7 7 0 0 0 0 14ZM15.500 15.500l5 5",
  stop: "M12 7.500v5.500M12 16.500v.1M12 3.500a8.500 8.500 0 1 0 0 17 8.500 8.500 0 0 0 0-17z",
  calendar: "M4.500 6h15v14h-15zM4.500 10h15M8.500 3.500V7M15.500 3.500V7",
} as const;
export type IconName = keyof typeof paths;

/** Only where a picture stands alone, such as the cross of a dialog. A word never gets one in front of it. */
export function Icon({ name, size = 18 }: { name: IconName; size?: number }) {
  return (
    <svg className="icon" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
      <path d={paths[name]} />
    </svg>
  );
}

export const Logo = () => (
  <span className="logo">
    <svg width="26" height="26" viewBox="0 0 26 26" aria-hidden="true"><path d="M4 23V11a9 9 0 0 1 18 0v12" fill="none" stroke="currentColor" strokeWidth="4" /><path d="M11 23v-9h4v9z" fill="currentColor" /></svg>
    Harbor
  </span>
);
