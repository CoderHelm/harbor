-- Whether what a message told a coach is still so for at least one of its classes that is to come. A class that was moved again,
-- or put back, no longer stands where the message says.
CREATE OR REPLACE FUNCTION messages.coach_holds(h jsonb) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM jsonb_array_elements_text(h -> 'sessions') x JOIN bookings.session s ON s.id = x::uuid
    WHERE s.starts_at > now() AND (s.state = 'cancelled') = (h ->> 'is' = 'cancelled') AND CASE h ->> 'is'
      WHEN 'cancelled' THEN true
      WHEN 'asked' THEN EXISTS (SELECT 1 FROM bookings.cover_request r WHERE r.session_id = s.id AND r.state = 'open' AND h -> 'covers' ? r.id::text)
      ELSE (h ->> 'is' <> 'teaches_not') = EXISTS (SELECT 1 FROM bookings.session_staff t WHERE t.session_id = s.id AND t.instructor_id = (h ->> 'coach')::uuid AND t.removed_at IS NULL)
        AND (h ->> 'is' <> 'moved' OR h -> 'at' ->> x = concat_ws(' ', extract(epoch FROM s.starts_at)::bigint, extract(epoch FROM s.ends_at)::bigint, s.space_id)) END)
$$;
