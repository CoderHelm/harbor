-- Whose card or name was at the desk for this visit, when it was another of the family. It keeps no reference, so that joining two records
-- of a person never has to look through every visit.
ALTER TABLE access.entry ADD COLUMN came_with uuid;
ANALYZE access.entry (came_with);
