import { useInfiniteQuery } from "@tanstack/react-query";
import { useState } from "react";
import { momentIn } from "../../format";
import { Dialog, More } from "../../ui";
import { call, type Message, useVisit } from "./data";
import { Nothing, Part, Row } from "./parts";

type Batch = { messages: Message[]; next: string | null };

export function Messages() {
  const asked = useInfiniteQuery({
    queryKey: ["my", "messages"], initialPageParam: "", getNextPageParam: (p: Batch) => p.next ?? undefined,
    queryFn: ({ pageParam }) => call<Batch>(`/messages?limit=20${pageParam && `&after=${pageParam}`}`),
  });
  const [open, setOpen] = useState<Message>();
  const zone = useVisit().data?.club.time_zone ?? "UTC";
  const all = asked.data?.pages.flatMap((p) => p.messages) ?? [];
  return (
    <>
      <h1 tabIndex={-1}>Messages</h1>
      <Part title="From the club" asked={asked} rows={5}>
        {all.length ? <ul>{all.map((m) => <Row key={m.id} title={m.subject} text={[momentIn(m.sent_at, zone), m.club].filter(Boolean).join(", ")} onOpen={() => setOpen(m)} />)}</ul> : <Nothing>No messages yet.</Nothing>}
        {asked.hasNextPage && <More busy={asked.isFetchingNextPage} load={() => asked.fetchNextPage()} />}
      </Part>
      {open && <Dialog title={open.subject} onClose={() => setOpen(undefined)}><p className="quiet">{momentIn(open.sent_at, zone)}</p><p className="m-letter">{open.body ?? "This message had a personal link, so it is not shown here."}</p></Dialog>}
    </>
  );
}
