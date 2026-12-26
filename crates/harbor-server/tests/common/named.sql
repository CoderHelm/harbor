-- Gives a person of `fill.sql` a name, a preferred name, an email, a phone number and an address, in every place that shows one.
CREATE OR REPLACE FUNCTION filled.name(word text, first text, last text) RETURNS void LANGUAGE plpgsql AS $$
DECLARE who uuid := filled.key('people.person', word); theirs uuid := filled.key('memberships.membership', word); mail text := lower(first || '.' || last || '@example.com');
BEGIN
  SET LOCAL session_replication_role = replica;
  UPDATE people.person SET first_name = first, last_name = last, preferred_name = left(first, 5) || 'y' WHERE id = who;
  UPDATE people.listed SET first_name = lower(first), last_name = lower(last), words = lower(first || ' ' || last || ' ' || mail) WHERE id = who;
  DELETE FROM people.person_contact WHERE person_id = who;
  INSERT INTO people.person_contact (id, person_id, kind, value, line1, city, country, is_primary) VALUES
    (gen_random_uuid(), who, 'email', mail, NULL, NULL, NULL, true),
    (gen_random_uuid(), who, 'phone', '+1 555 01 ' || last, NULL, NULL, NULL, true),
    (gen_random_uuid(), who, 'address', NULL, '41 ' || last || ' Bend', 'Tidewater', 'US', true);
  UPDATE people.company_employee SET name = first || ' ' || last, email = mail WHERE person_id = who;
  UPDATE billing.invoice i SET bill_to = jsonb_build_object('name', first || ' ' || last, 'address', '41 ' || last || ' Bend' || chr(10) || 'Tidewater')
    FROM billing.account a WHERE a.id = i.account_id AND a.person_id = who;
  UPDATE billing.owing SET payer = first || ' ' || last WHERE person_id = who;
  UPDATE documents.document SET signed_name = first || ' ' || last WHERE signer_person_id = who;
  UPDATE messages.message SET address = mail, subject = 'Welcome ' || first, preview = 'Hi ' || first, body = 'Hi ' || first || ', see you soon' WHERE person_id = who;
  -- A membership Harbor can work out, as if it was moved in, that ends soon.
  DELETE FROM memberships.membership_start WHERE membership_id = theirs;
  DELETE FROM memberships.membership_freeze WHERE membership_id = theirs;
  DELETE FROM memberships.membership_share WHERE membership_id = theirs;
  DELETE FROM memberships.membership_addon WHERE membership_id = theirs;
  UPDATE memberships.membership SET state = 'active', starts_on = '2020-01-01', ends_on = NULL, commitment_ends_on = NULL WHERE id = theirs;
  UPDATE memberships.membership_person SET role = 'holder', starts_on = '2020-01-01', ends_on = NULL WHERE membership_id = theirs;
  UPDATE memberships.membership_price_line SET reason = 'imported', starts_on = '2020-01-01', ends_on = NULL WHERE membership_id = theirs;
  UPDATE memberships.membership_change SET kind = 'cancel', effective_on = current_date + 30, details = jsonb_build_object('what', 'cancel', 'asked_on', current_date) WHERE membership_id = theirs;
  UPDATE bookings.session SET starts_at = '2030-01-07T15:00:00Z', ends_at = '2030-01-07T16:00:00Z';
END $$;
