import subprocess, sys
D="crates/harbor-server/"; M=D+"migrations/0048_privacy.sql"; N=D+"migrations/0049_privacy_requests.sql"; P=D+"src/privacy/"
B=[
("what came before Harbor knew whose it was stays",M,"DELETE FROM platform.incoming_change c USING platform.import_record r\n    WHERE c.person_id IS NULL","DELETE FROM platform.incoming_change c USING platform.import_record r\n    WHERE false","erasing","an_import_does_not_bring_them_back"),
("a waiting import keeps what it shows",M,"UPDATE platform.import_batch SET sketch = privacy.without(sketch, words) WHERE sketch IS NOT NULL;","","erasing","an_import_does_not_bring_them_back"),
("the program may not move an erasure",D+"src/grants.sql","GRANT UPDATE (person_id) ON privacy.erasure TO harbor_app;","","privacy","the_program_may_move_what_follows_a_merge"),
("a no to photos is lost",N,"CREATE TRIGGER a_no_stays AFTER UPDATE ON privacy.consent REFERENCING NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION privacy.a_no_stays();","","guarded","privacy_follows_a_merge"),
("two limits stop a merge",N,"RETURN CASE WHEN EXISTS (SELECT 1 FROM privacy.limit_on WHERE person_id = NEW.person_id AND what = NEW.what AND ended_at IS NULL) THEN NULL ELSE NEW END;","RETURN NEW;","guarded","privacy_follows_a_merge"),
("an erasing takes another record along",D+"src/merge.rs","e.done_at IS NULL AND e.stopped_at IS NULL ORDER BY p.id = $1 DESC","false ORDER BY p.id = $1 DESC","guarded","privacy_follows_a_merge"),
]
bad=0
for name,f,a,b,t,test in B:
    s=open(f).read()
    if s.count(a)!=1: print("CANNOT",name,s.count(a)); bad+=1; continue
    n=s.replace(a,b)
    if "%L" in b: n=n.replace("t WHERE %s OR ''people.person_note'' = %L', h.table_name, h.of_people)","t WHERE %s OR ''people.person_note'' = %L', h.table_name, h.of_people, h.table_name)")
    open(f,"w").write(n)
    r=subprocess.run(["cargo","test","--locked","-p","harbor-server","--test",t,"--",test,"--exact"],capture_output=True,text=True)
    open(f,"w").write(s)
    why=[l for l in r.stdout.splitlines() if "panicked at" in l or "still there" in l or l.startswith(("people.","platform.","  left:","assertion","changed for"))][:5]
    red = r.returncode!=0 and "test result: FAILED" in r.stdout
    print("RED" if red else "GREEN OR BROKEN",name,why, "" if red else r.stderr[-1500:],flush=True); bad+=not red
sys.exit(bad>0)
