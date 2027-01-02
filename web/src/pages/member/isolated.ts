/**
 * A name in Hebrew or Arabic letters, kept in one piece inside a line of English. Without this a comma, an amount or a number of
 * days after it is drawn on its other side. The two signs around it are not drawn. Every other name comes back as it is.
 */
export const isolated = (name: string) => (/[\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufefc]/.test(name) ? `\u2068${name}\u2069` : name);
