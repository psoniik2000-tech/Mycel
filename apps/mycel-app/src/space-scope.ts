export type ScopedSpace = {
  id: string;
  name: string;
  archiveOnly?: boolean;
  profileOwner?: string | null;
};

/** Mirror the native forwarding boundary. Unassigned legacy spaces are kept,
 * but not listed with (or automatically opened from) somebody else's account. */
export function spacePeers<T extends ScopedSpace>(spaces: T[], current: string, personal: string): T[] {
  const root = (s?: T) => {
    if (!s || s.archiveOnly) return undefined;
    if (s.name === personal) return s.id;
    return spaces.find((p) => p.id === s.profileOwner && p.name === personal && !p.archiveOnly)?.id;
  };
  const from = spaces.find((s) => s.id === current);
  if (!from || from.archiveOnly) return [];
  const account = root(from);
  return spaces.filter((s) => {
    if (s.id === current || s.archiveOnly) return false;
    const another = root(s);
    return account ? another === account : !another && !s.profileOwner && !from.profileOwner;
  });
}
