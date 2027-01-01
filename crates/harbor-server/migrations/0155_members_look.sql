-- How a club looks to its members: a color, a logo and a picture. The row without a club is for all clubs, and a club without a row
-- follows it. The shades that were worked out from the color are kept with it, so that no update ever changes them.
CREATE TABLE members.look (
  id          uuid PRIMARY KEY,
  club_id     uuid UNIQUE NULLS NOT DISTINCT REFERENCES platform.club (id),
  -- empty once a club follows the look of all clubs again
  settings    jsonb,
  version     int NOT NULL DEFAULT 1,
  updated_at  timestamptz NOT NULL DEFAULT now()
);

-- What members see of an activity. Without one they see a calm field in the color of the club.
ALTER TABLE bookings.activity ADD COLUMN member_image_id uuid REFERENCES catalog.image (id);

-- What members may see of a coach besides the name. It is shown only for as long as what the coach agreed to, with a sign-in of their
-- own, is still what stands here: the yes keeps the photo and the text it was given for.
ALTER TABLE bookings.instructor
  ADD COLUMN member_text text CHECK (char_length(member_text) BETWEEN 1 AND 240),
  -- what somebody else on the staff said, and nothing while nobody did
  ADD COLUMN adult boolean,
  ADD COLUMN members_agreed_at timestamptz,
  ADD COLUMN agreed_photo_key text,
  ADD COLUMN agreed_text text,
  ADD CONSTRAINT instructor_agreed CHECK (members_agreed_at IS NOT NULL OR (agreed_photo_key IS NULL AND agreed_text IS NULL));
