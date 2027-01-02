import { useInfiniteQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import { momentIn } from "../../format";
import { More } from "../../ui";
import { call, type Message, said, useVisit } from "./data";
import { Back, both, Nothing, Part, Row, Sheet, useWide } from "./parts";

type Batch = { messages: Message[]; next: string | null };

export function Messages() {
  const asked = useInfiniteQuery({
    queryKey: ["my", "messages"], initialPageParam: "", getNextPageParam: (p: Batch) => p.next ?? undefined,
    queryFn: ({ pageParam }) => call<Batch>(`/messages?limit=20${pageParam && `&after=${pageParam}`}`),
  });
  const [open, setOpen] = useState<Message>();
  // The times are by the clock of the club, so nothing is listed before it is known.
  const visit = useVisit(), zone = visit.data?.club.time_zone;
  const all = asked.data?.pages.flatMap((p) => p.messages) ?? [];
  const wide = useWide(), shown = open ?? all[0], many = new Set(all.map((m) => m.club)).size > 1;
  return (
    <>
      <Back />
      <h1 tabIndex={-1}>Messages</h1>
      <div className="m-two">
        <Part title={many ? "From your clubs" : "From the club"} asked={both(asked, visit)} rows={5} end={<Link className="m-word" to="/my/choices">What we send you</Link>}>
          {all.length && zone ? <ul>{all.map((m) => <Row key={m.id} title={m.subject} text={said(momentIn(m.sent_at, zone), many && m.club)} on={wide && shown?.id === m.id} onOpen={() => setOpen(m)} />)}</ul> : <Nothing>No messages yet.</Nothing>}
          {asked.hasNextPage && <More busy={asked.isFetchingNextPage} load={() => asked.fetchNextPage()} />}
        </Part>
        {wide && shown && zone && <aside><section className="m-part" aria-live="polite"><h2>{shown.subject}</h2><Letter m={shown} zone={zone} /></section></aside>}
      </div>
      {!wide && open && zone && <Sheet title={open.subject} onClose={() => setOpen(undefined)}><Letter m={open} zone={zone} /></Sheet>}
    </>
  );
}

const Letter = ({ m, zone }: { m: Message; zone: string }) => <><p className="m-note">{momentIn(m.sent_at, zone)}</p><p className="m-letter">{m.body ?? "This message had a personal link, so it is not shown here."}</p></>;
