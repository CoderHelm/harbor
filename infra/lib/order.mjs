const listed = (value) => [value ?? []].flat();

/** The resources that a value names. What stands behind a condition is not named in every install. */
function names(value, found, behind) {
  if (Array.isArray(value)) for (const v of value) names(v, found, behind);
  else if (value && typeof value === "object" && (behind || !value["Fn::If"])) {
    const text = listed(value["Fn::Sub"])[0];
    found.push(value.Ref, listed(value["Fn::GetAtt"])[0], ...(typeof text === "string" ? [...text.matchAll(/\$\{(\w+)/g)].map((m) => m[1]) : []));
    for (const v of Object.values(value)) names(v, found, behind);
  }
  return found;
}

/** Makes everything in a stack wait for one resource, apart from what that one waits for itself. */
export function waitFor(resources, first) {
  const next = (id, behind) => [...listed(resources[id].DependsOn), ...names(resources[id].Properties, [], behind)].filter((n) => resources[n]);
  const before = new Set([first]), look = [first];
  while (look.length) for (const n of next(look.pop(), true)) if (!before.has(n)) { before.add(n); look.push(n); }
  const waits = (id, seen) => next(id, false).some((n) => n === first || (!resources[n].Condition && !seen.has(n) && waits(n, seen.add(n))));
  for (const [id, resource] of Object.entries(resources)) {
    if (!before.has(id) && !waits(id, new Set())) resource.DependsOn = [...listed(resource.DependsOn), first];
  }
}
