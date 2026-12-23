-- Every time memberships are read, Harbor asks which accounts were made one with another. There are few of them.
CREATE INDEX account_merged ON billing.account (merged_into) WHERE merged_into IS NOT NULL;
