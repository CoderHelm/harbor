-- One row in every table, all pointing at each other, for one invented person. Every column that takes words gets
-- `word` in tables about a person, and `other` in the rest. A new table is filled by itself; one with a rule of its own
-- needs a line in `special`.
CREATE SCHEMA IF NOT EXISTS filled;

CREATE OR REPLACE FUNCTION filled.key(tab text, word text) RETURNS uuid LANGUAGE sql IMMUTABLE AS $$ SELECT md5(tab || word)::uuid $$;

CREATE OR REPLACE FUNCTION filled.fill(word text, other text, about text[], special jsonb) RETURNS text[] LANGUAGE plpgsql AS $$
DECLARE t record; c record; r jsonb; v jsonb; w text; chk text; m text[]; failed text[] := '{}';
BEGIN
  SET LOCAL session_replication_role = replica;
  FOR t IN SELECT k.oid, n.nspname || '.' || k.relname AS name FROM pg_class k JOIN pg_namespace n ON n.oid = k.relnamespace
    WHERE k.relkind = 'r' AND n.nspname NOT IN ('pg_catalog', 'information_schema', 'filled') AND n.nspname !~ '^pg_' AND k.relname NOT IN ('_sqlx_migrations', 'held', 'print_key', 'erasure', 'elsewhere', 'file_to_go', 'print') ORDER BY 2 LOOP
    r := '{}';
    SELECT string_agg(pg_get_constraintdef(x.oid), ' ') INTO chk FROM pg_constraint x WHERE x.conrelid = t.oid AND x.contype = 'c';
    FOR c IN SELECT a.attname::text AS col, ty.typname::text AS typ, a.attnotnull AS needed, pg_get_expr(d.adbin, d.adrelid) AS usual, f.ref, f.refcol, a.attidentity <> '' OR a.attgenerated <> '' AS made
      FROM pg_attribute a JOIN pg_type ty ON ty.oid = a.atttypid LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
      LEFT JOIN LATERAL (SELECT rn.nspname || '.' || rk.relname AS ref, ra.attname::text AS refcol FROM pg_constraint x JOIN pg_class rk ON rk.oid = x.confrelid JOIN pg_namespace rn ON rn.oid = rk.relnamespace
        JOIN pg_attribute ra ON ra.attrelid = x.confrelid AND ra.attnum = x.confkey[1] WHERE x.contype = 'f' AND x.conrelid = a.attrelid AND x.conkey[1] = a.attnum AND cardinality(x.conkey) = 1 LIMIT 1) f ON true
      WHERE a.attrelid = t.oid AND a.attnum > 0 AND NOT a.attisdropped LOOP
      CONTINUE WHEN c.made;
      w := CASE WHEN coalesce(c.ref, t.name) = ANY (about) THEN word ELSE other END;
      m := regexp_match(chk, '\(*' || c.col || '\)? = ANY \(ARRAY\[''([^'']*)''');
      v := CASE
        WHEN special -> t.name ? c.col THEN special -> t.name -> c.col
        WHEN special -> '*' ? c.col THEN special -> '*' -> c.col
        WHEN m IS NOT NULL THEN to_jsonb(m[1])
        WHEN c.typ = 'uuid' AND c.ref IS NOT NULL AND c.ref = t.name THEN 'null'
        WHEN c.typ = 'uuid' AND c.ref IS NOT NULL THEN to_jsonb(filled.key(coalesce((SELECT rn.nspname || '.' || rk.relname FROM pg_constraint x JOIN pg_class rk ON rk.oid = x.confrelid
          JOIN pg_namespace rn ON rn.oid = rk.relnamespace JOIN pg_attribute xa ON xa.attrelid = x.conrelid AND xa.attnum = x.conkey[1] WHERE x.contype = 'f' AND x.conrelid = c.ref::regclass AND cardinality(x.conkey) = 1 AND xa.attname = c.refcol LIMIT 1), c.ref), w))
        WHEN c.typ = 'uuid' AND c.col = 'person_id' THEN to_jsonb(filled.key('people.person', word))
        WHEN c.typ = 'uuid' THEN to_jsonb(filled.key(t.name, w))
        WHEN c.typ IN ('text', 'varchar') THEN to_jsonb(w)
        WHEN c.typ = 'bpchar' THEN to_jsonb(CASE WHEN c.col ~ 'country' THEN 'US' ELSE 'USD' END)
        WHEN c.typ IN ('json', 'jsonb') THEN jsonb_build_object('kind', 'staff', 'id', filled.key('platform.staff_user', word), 'name', w)
        WHEN c.typ = '_text' THEN jsonb_build_array(w)
        WHEN c.typ = 'bytea' THEN to_jsonb('\x' || encode(sha256(convert_to(w, 'UTF8')), 'hex'))
        WHEN c.usual IS NOT NULL THEN NULL
        WHEN NOT c.needed THEN 'null'
        WHEN c.typ IN ('int2', 'int4', 'int8', 'numeric', 'float8') THEN to_jsonb(1)
        WHEN c.typ = 'bool' THEN to_jsonb(false)
        WHEN c.typ = 'date' THEN to_jsonb(current_date)
        WHEN c.typ = 'time' THEN to_jsonb('09:00'::text)
        WHEN c.typ ~ '^_' THEN '[]'
        ELSE to_jsonb(now()) END;
      -- What has to differ from one person to the next.
      IF v = '"$n"' THEN v := to_jsonb(abs(hashtext(word)) % 100000); ELSIF v = '"$key"' THEN v := to_jsonb(filled.key('own', word));
        ELSIF v #>> '{}' LIKE '$key:%' THEN v := to_jsonb(filled.key(substr(v #>> '{}', 6), word)); END IF;
      IF v #>> '{}' LIKE '%{w}%' THEN v := to_jsonb(replace(v #>> '{}', '{w}', word)); END IF;
      IF v IS NOT NULL THEN r := r || jsonb_build_object(c.col, v); END IF;
    END LOOP;
    BEGIN
      EXECUTE format('INSERT INTO %1$s (%2$s) SELECT %2$s FROM jsonb_populate_record(NULL::%1$s, $1)' || CASE WHEN t.name = ANY (about) THEN '' ELSE ' ON CONFLICT DO NOTHING' END, t.name,
        (SELECT string_agg(quote_ident(k), ', ' ORDER BY k) FROM jsonb_object_keys(r) k)) USING r;
    EXCEPTION WHEN OTHERS THEN
      failed := failed || (t.name || ': ' || SQLERRM);
    END;
  END LOOP;
  RETURN failed;
END $$;

-- Where a word stands anywhere in the database, as table, column and how many rows.
CREATE OR REPLACE FUNCTION filled.found(word text) RETURNS TABLE (tab text, col text, n bigint) LANGUAGE plpgsql AS $$
DECLARE t record;
BEGIN
  FOR t IN SELECT n.nspname || '.' || k.relname AS name FROM pg_class k JOIN pg_namespace n ON n.oid = k.relnamespace
    WHERE k.relkind = 'r' AND n.nspname NOT IN ('pg_catalog', 'information_schema', 'filled') AND n.nspname !~ '^pg_' ORDER BY 1 LOOP
    RETURN QUERY EXECUTE format('SELECT %L::text, e.key, count(*) FROM %s t, jsonb_each_text(to_jsonb(t)) e WHERE strpos(lower(e.value), lower($1)) > 0 GROUP BY 2', t.name, t.name) USING word;
  END LOOP;
END $$;

-- Every row that has a word or an id of a person, to see that nothing about them changed.
CREATE OR REPLACE FUNCTION filled.state(word text) RETURNS TABLE (tab text, was text) LANGUAGE plpgsql AS $$
DECLARE t record;
BEGIN
  FOR t IN SELECT n.nspname || '.' || k.relname AS name FROM pg_class k JOIN pg_namespace n ON n.oid = k.relnamespace
    WHERE k.relkind = 'r' AND n.nspname NOT IN ('pg_catalog', 'information_schema', 'filled') AND n.nspname !~ '^pg_' ORDER BY 1 LOOP
    RETURN QUERY EXECUTE format('SELECT %L::text, md5(string_agg(to_jsonb(t)::text, '','' ORDER BY to_jsonb(t)::text)) FROM %s t WHERE strpos(to_jsonb(t)::text, $1) > 0 OR strpos(to_jsonb(t)::text, filled.key(''people.person'', $1)::text) > 0', t.name, t.name) USING word;
  END LOOP;
END $$;
