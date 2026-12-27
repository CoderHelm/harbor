import { may, useSession } from "../session";
import { Empty, LinkButton, Page } from "../ui";
import { SetUpToday, useSetup } from "./set-up";
import { FirstDayOf } from "./team";

/** The overview while there is no club or no member yet: what to do first. */
export function NothingYet({ clubs }: { clubs: number }) {
  const setup = useSetup(), session = useSession().data;
  if (setup.data?.next) return <FirstDayOf clubs={clubs} />;
  return (
    <Page title="Overview">
      <SetUpToday />
      <Empty title="Nothing here yet" action={<div className="actions"><LinkButton kind="main" to="/move">Move your data in</LinkButton>{may(session, ["settings.manage"]) && <LinkButton to="/settings/clubs/new">Add a club</LinkButton>}</div>}>Bring your clubs, people and memberships from your old system. Nothing is saved until you have checked it. Or start with an empty club.</Empty>
    </Page>
  );
}
