import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import api, { ask } from "../../api";
import { Button, Dialog, TextButton } from "../../ui";

/** The club's privacy notice, on pages people open without signing in. Nothing is shown while the club has none. */
export function PrivacyLink() {
  const q = useQuery({ queryKey: ["privacy-notice"], retry: false, staleTime: 300_000, queryFn: () => ask(api.GET("/v1/privacy/notice")) });
  const [open, setOpen] = useState(false);
  if (!q.data) return null;
  if (q.data.link) return <p className="quiet"><a className="link" href={q.data.link} target="_blank" rel="noreferrer">Privacy notice</a></p>;
  return (
    <>
      <p className="quiet"><TextButton onClick={() => setOpen(true)}>Privacy notice</TextButton></p>
      {open && <Dialog title="Privacy notice" wide onClose={() => setOpen(false)}><p className="said">{q.data.words}</p><footer><Button kind="main" onClick={() => setOpen(false)}>Done</Button></footer></Dialog>}
    </>
  );
}
