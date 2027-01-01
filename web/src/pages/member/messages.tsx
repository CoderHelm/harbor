import { useInfiniteQuery } from "@tanstack/react-query";
import { useState } from "react";
import { momentIn } from "../../format";
import { More } from "../../ui";
import { call, type Message, useVisit } from "./data";
import { Back, both, Nothing, Part, Row, Sheet } from "./parts";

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
  return (
    <>
      <Back />
      <h1 tabIndex={-1}>Messages</h1>
      <Part title="From the club" asked={both(asked, visit)} rows={5}>
        {all.length && zone ? <ul className="m-list">{all.map((m) => <Row key={m.id} title={m.subject} text={[momentIn(m.sent_at, zone), m.club].filter(Boolean).join(", ")} onOpen={() => setOpen(m)} />)}</ul> : <Nothing>No messages yet.</Nothing>}
        {asked.hasNextPage && <More busy={asked.isFetchingNextPage} load={() => asked.fetchNextPage()} />}
      </Part>
      {open && zone && <Sheet title={open.subject} onClose={() => setOpen(undefined)}><p className="quiet">{momentIn(open.sent_at, zone)}</p><p className="m-letter">{open.body ?? "This message had a personal link, so it is not shown here."}</p></Sheet>}
    </>
  );
}
