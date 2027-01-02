const paths = {
  close: "M6 6l12 12M18 6 6 18",
  check: "M5 12.500 10 17.500 19 7",
  back: "M14.500 6l-6 6 6 6",
  next: "M9.500 6l6 6-6 6",
  leave: "M19.500 12H5M11 6l-6 6 6 6",
  sound: "M4 9.500v5h3.500L12 18.500v-13L7.500 9.500zM15.500 9a4.200 4.200 0 0 1 0 6M18 6.500a7.800 7.800 0 0 1 0 11",
  silent: "M4 9.500v5h3.500L12 18.500v-13L7.500 9.500zM15.500 9.500l5 5M20.500 9.500l-5 5",
  down: "M7 10l5 5 5-5",
  stop: "M12 7.500v5.500M12 16.500v.1M12 3.500a8.500 8.500 0 1 0 0 17 8.500 8.500 0 0 0 0-17z",
  camera: "M4 7.500h3.500l1.500-2.500h6l1.500 2.500H20V19H4zM12 16.500a3.500 3.500 0 1 0 0-7 3.500 3.500 0 0 0 0 7Z",
  calendar: "M4.500 6h15v14h-15zM4.500 10h15M8.500 3.500V7M15.500 3.500V7",
  search: "M10.500 17.500a7 7 0 1 0 0-14 7 7 0 0 0 0 14ZM15.500 15.500l5 5",
  overview: "M4 20V11M10 20V4M16 20v-7M21 20H3",
  desk: "M3.500 12h17M5.500 12v8M18.500 12v8M8 12V5h8v7",
  people: "M9 11.500a3.500 3.500 0 1 0 0-7 3.500 3.500 0 0 0 0 7ZM2.500 20c0-3.600 2.900-5.500 6.500-5.500s6.500 1.900 6.500 5.500M16 11.200a3 3 0 0 0 0-5.800M18.500 14.800c1.900.8 3 2.500 3 5.200",
  billing: "M3.500 6h17v12.500h-17zM3.500 10h17M7 15h4",
  plans: "M12.500 4H20v7.500l-8.500 8.500L4 12.500zM16 8h.01",
  reports: "M4 4v16h16M8 15l3.500-4 3 2.500L19.500 8",
  settings: "M4 7h9M17 7h3M4 17h3M11 17h9M15 9.500a2.500 2.500 0 1 0 0-5 2.500 2.500 0 0 0 0 5ZM9 19.500a2.500 2.500 0 1 0 0-5 2.500 2.500 0 0 0 0 5Z",
  approve: "M4.500 4.500h15v15h-15zM8.500 12l2.500 2.500 4.500-5",
  jobs: "M12 3.500a8.500 8.500 0 1 0 8.500 8.500M12 7.500V12l3 2",
  help: "M12 20.500a8.500 8.500 0 1 0 0-17 8.500 8.500 0 0 0 0 17ZM9.500 9.500a2.500 2.500 0 1 1 3.500 2.300c-.7.300-1 .8-1 1.700M12 16.500h.01",
  fold: "M4 5h16v14H4zM9.500 5v14",
  menu: "M4 7h16M4 12h16M4 17h16",
  columns: "M4 5h16v14H4zM9.300 5v14M14.700 5v14",
  filter: "M4 6.500h16M7 12h10M10 17.500h4",
  plus: "M12 5v14M5 12h14",
  more: "M5 12a1 1 0 1 0 2 0 1 1 0 1 0-2 0M11 12a1 1 0 1 0 2 0 1 1 0 1 0-2 0M17 12a1 1 0 1 0 2 0 1 1 0 1 0-2 0",
  up: "M7 14l5-5 5 5",
  out: "M12 4v11M7.500 10.500 12 15l4.500-4.500M5 20h14",
  open: "M13 5h6v6M19 5l-8.500 8.500M10 5H5v14h14v-5",
  copy: "M9 9h11v11H9zM15 9V4H4v11h5",
  history: "M4 12a8 8 0 1 0 2.500-5.800M4 4.500V8.500h4M12 8v4.500l3 1.500",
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
