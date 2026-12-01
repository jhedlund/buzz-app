// Thread tab names from plugins (`ThreadLabeler`): asked only for a thread tab
// the person hasn't named here, in contribution-key order.
import { useMemo, useSyncExternalStore } from "react";
import type {
  ContributionReader,
  ThreadLabeler,
} from "../../features/conversation/contracts";
import type { RelaySession } from "../../features/relay/session";

/** As long as a label drawn from a thread's first line. */
export const MAX_THREAD_LABEL = 80;
// One line: controls and line separators become spaces, and bidi formatting
// goes, so a plugin's label can't reorder the tab strip around it.
const BREAKS = /[\p{Cc}\u2028\u2029]/gu;
const BIDI = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/gu;

export function cleanThreadLabel(value: unknown) {
  if (typeof value !== "string") return undefined;
  const text = value
    .replace(BIDI, "")
    .replace(BREAKS, " ")
    .replace(/\s+/g, " ")
    .trim();
  if (!text) return undefined;
  const chars = [...text];
  return chars.length > MAX_THREAD_LABEL
    ? `${chars
        .slice(0, MAX_THREAD_LABEL - 1)
        .join("")
        .trimEnd()}…`
    : text;
}

/** The first labeler's non-blank label for a thread; a throw is no answer. */
export function pluginThreadLabel(
  labelers: readonly ThreadLabeler[],
  session: RelaySession,
  channelId: string,
  rootId: string,
) {
  for (const labeler of labelers) {
    try {
      const label = cleanThreadLabel(labeler.label(session, channelId, rootId));
      if (label) return label;
    } catch {
      // A broken plugin leaves the tab its own label.
    }
  }
  return undefined;
}

/** The current labelers in contribution-key order, and a version that moves
 * whenever the set changes or any of them says a label for `session` may
 * have changed. Only while `active` (some thread tab needs a label) does it
 * subscribe to the labelers, so a plugin starts no work for a workspace with
 * nothing to name. */
export function useThreadLabelers(
  reader: ContributionReader<ThreadLabeler> | undefined,
  session: RelaySession,
  active = true,
) {
  const registered = useSyncExternalStore(
    reader?.subscribe ?? idle,
    reader?.snapshot ?? none,
    reader?.snapshot ?? none,
  );
  // The registry lists contributions as they register, so a plugin turned
  // off and on again would otherwise move behind the others.
  const labelers = useMemo(
    () =>
      [...registered].sort((a, b) =>
        a.key < b.key ? -1 : a.key > b.key ? 1 : 0,
      ),
    [registered],
  );
  const store = useMemo(() => {
    let version = 0;
    return {
      read: () => version,
      subscribe(listener: () => void) {
        if (!active) return () => {};
        const changed = () => {
          version += 1;
          listener();
        };
        const stops = labelers.map((labeler) => {
          try {
            return labeler.subscribe(session, changed);
          } catch {
            return () => {};
          }
        });
        // A label that changed between render and these subscriptions sent
        // no notice to anyone; read every label again once.
        changed();
        return () => {
          for (const stop of stops)
            try {
              stop();
            } catch {
              // Already gone with its plugin.
            }
        };
      },
    };
  }, [labelers, session, active]);
  const version = useSyncExternalStore(store.subscribe, store.read, store.read);
  return { labelers, version };
}

const idle = () => () => {};
const EMPTY: readonly never[] = [];
const none = () => EMPTY;
