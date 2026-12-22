import type { ReactNode } from "react";

const memberships: Record<string, string> = { active: "Active", frozen: "Frozen", pending: "Starts soon", ended: "Ended" };
/** The state of a membership is a word. */
export const stateWord = (state: string) => memberships[state] ?? state;

/** A problem, in red words. Nothing else is red. */
export const Problem = ({ children }: { children: ReactNode }) => <span className="problem">{children}</span>;
