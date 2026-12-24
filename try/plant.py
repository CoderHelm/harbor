import sys
p = sys.argv[1]
t = open(p).read()
a = 'return was && shown(was) === shown(r) ? was : undefined;'
assert t.count(a) == 1
open(p, 'w').write(t.replace(a, 'return was && shown(r) ? r : undefined;'))
