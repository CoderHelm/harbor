-- What a payer was told that a month will take, or would have been told if it were not the usual amount. Only the newest row whose
-- day has come counts, so that somebody told of a higher amount later is not charged it before its own day.
CREATE TABLE billing.told (
  id           uuid PRIMARY KEY,
  club_id      uuid NOT NULL REFERENCES platform.club (id),
  -- the first day of the month
  month        date NOT NULL CHECK (extract(day FROM month) = 1),
  account_id   uuid NOT NULL REFERENCES billing.account (id),
  -- what is charged after credit, with all their ways to pay together
  amount_minor bigint NOT NULL CHECK (amount_minor >= 0),
  -- what was charged last. Empty before the first payment
  usual_minor  bigint,
  currency     char(3) NOT NULL,
  -- with tax: `memberships` and `bookings` by their id, and `other`
  made_of      jsonb NOT NULL,
  -- the lines of the bill in words, and the months they are for
  items        text[] NOT NULL,
  months       date[] NOT NULL,
  -- a message says it. Otherwise it is only kept to compare with
  tells        boolean NOT NULL,
  -- told again at the hour of the run or later, because the amount had grown
  again        boolean NOT NULL DEFAULT false,
  told_on      date NOT NULL,
  charged_from date NOT NULL CHECK (charged_from >= told_on),
  created_at   timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX told_of_month ON billing.told (club_id, month, account_id);
CREATE INDEX told_account ON billing.told (account_id);
CREATE INDEX told_tells ON billing.told (charged_from) WHERE tells;

-- The months whose amounts were worked out in time to tell them. In any other month everybody is charged as the run says.
CREATE TABLE billing.told_month (
  club_id   uuid NOT NULL REFERENCES platform.club (id),
  month     date NOT NULL CHECK (extract(day FROM month) = 1),
  asked_at  timestamptz NOT NULL,
  -- null until it is done
  looked_at timestamptz,
  PRIMARY KEY (club_id, month)
);

-- They are told a higher amount first, and are not charged before this day. Empty for everybody else.
ALTER TABLE billing.run_item ADD COLUMN charged_from date;
-- Their own amount has grown. Whoever shares a membership with them waits as well.
ALTER TABLE billing.run_item ADD COLUMN grown boolean NOT NULL DEFAULT false;

-- What became of the message about such an amount.
CREATE INDEX message_told ON messages.message ((holds ->> 'told')) WHERE holds ? 'told';
