-- A gift card pays at the desk, and what comes back goes back to the same card.
ALTER TABLE billing.gift_card_move DROP CONSTRAINT gift_card_move_kind_check;
ALTER TABLE billing.gift_card_move ADD CONSTRAINT gift_card_move_kind_check CHECK (kind IN ('sold', 'used', 'taken_back', 'given_back'));

UPDATE desk.pay_method SET asks = 'Code on the card' WHERE code = 'gift_card';

-- what this payment took off the card, or gave back to it
ALTER TABLE desk.sale_payment ADD COLUMN gift_card_move_id uuid UNIQUE REFERENCES billing.gift_card_move (id);
ALTER TABLE desk.sale_payment ADD CONSTRAINT sale_payment_gift_card CHECK ((method = 'gift_card') = (gift_card_move_id IS NOT NULL));

-- A card pays at its own club, in its own currency, and never gets back more than it paid for that sale.
CREATE FUNCTION desk.gift_card_fits() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  s desk.sale;
  m billing.gift_card_move;
  paid bigint;
  back bigint;
BEGIN
  SELECT * INTO s FROM desk.sale WHERE id = NEW.sale_id;
  SELECT * INTO m FROM billing.gift_card_move WHERE id = NEW.gift_card_move_id;
  IF m.amount_minor <> (CASE s.kind WHEN 'return' THEN NEW.amount_minor ELSE -NEW.amount_minor END)
    OR NOT EXISTS (SELECT 1 FROM billing.gift_card WHERE id = m.gift_card_id AND club_id = s.club_id AND currency = s.currency) THEN
    RAISE EXCEPTION 'gift card % does not fit sale %', m.gift_card_id, s.id;
  END IF;
  IF s.kind = 'return' THEN
    SELECT coalesce(sum(sp.amount_minor), 0) INTO paid FROM desk.sale_payment sp JOIN billing.gift_card_move x ON x.id = sp.gift_card_move_id
      WHERE sp.sale_id = s.returns_id AND x.gift_card_id = m.gift_card_id;
    SELECT coalesce(sum(sp.amount_minor), 0) INTO back FROM desk.sale r JOIN desk.sale_payment sp ON sp.sale_id = r.id
      JOIN billing.gift_card_move x ON x.id = sp.gift_card_move_id WHERE r.returns_id = s.returns_id AND x.gift_card_id = m.gift_card_id;
    IF back > paid THEN
      RAISE EXCEPTION 'gift card % would get back more than it paid', m.gift_card_id;
    END IF;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER gift_card_fits AFTER INSERT ON desk.sale_payment FOR EACH ROW WHEN (NEW.gift_card_move_id IS NOT NULL)
  EXECUTE FUNCTION desk.gift_card_fits();
