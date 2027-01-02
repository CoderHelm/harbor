import { useLayoutEffect, useRef, useState } from "react";

/** A picture that is fetched before its place is painted. The element itself goes on the page, so nothing is fetched or read a second time. */
export type Fetched = { img: HTMLImageElement; is: "asked" | "there" | "lost"; /** When it is known whether it came. It never fails. */ known: Promise<void> };

export function fetched(address: string): Fetched {
  const img = new Image();
  img.alt = "";
  img.decoding = "sync";
  img.src = address;
  const its: Fetched = { img, is: "asked", known: img.decode().then(() => { its.is = "there"; }, () => { its.is = "lost"; }) };
  return its;
}

/** The place of a picture, as large before it comes as after, and also when it never does. */
export function Picture({ of, name }: { of: Fetched; name: string }) {
  const place = useRef<HTMLSpanElement>(null), [, look] = useState(0);
  useLayoutEffect(() => {
    let gone = false;
    const put = () => { if (!gone && of.is === "there") place.current!.append(of.img); };
    put();
    if (of.is === "asked") void of.known.then(() => { if (!gone) { put(); look((n) => n + 1); } });
    return () => { gone = true; of.img.remove(); };
  }, [of]);
  return <span ref={place} className={`${name} ${of.is}`} />;
}
