UPDATE catalog.kind SET definition = jsonb_set(definition, '{about}', '"The memberships people can buy, and their terms."')
  WHERE code = 'plan' AND definition ->> 'about' = 'A membership people join and pay for again and again.';
