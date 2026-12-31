-- Where a club reads what members answer to an email. Clubs that sent before there was one have none until they name it.
ALTER TABLE messages.club_rule ADD COLUMN replies text CHECK (replies ~ '^[^@[:space:],;]+@[^@[:space:],;]+$');
