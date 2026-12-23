-- The page of the club's own site that a payer came from, for the way back from Harbor's page to pay on.
-- It was checked against the app's addresses when the link was made.
CREATE TABLE members.way_back (
  link_id     uuid PRIMARY KEY REFERENCES billing.method_link (id),
  url         text NOT NULL CHECK (url <> ''),
  created_at  timestamptz NOT NULL DEFAULT now()
);
