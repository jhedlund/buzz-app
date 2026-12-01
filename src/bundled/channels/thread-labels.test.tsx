// @vitest-environment jsdom
import { act, render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { ThreadLabeler } from "../../features/conversation/contracts";
import type { RelaySession } from "../../features/relay/session";
import type { Contribution } from "../../plugins/contributions";
import {
  cleanThreadLabel,
  MAX_THREAD_LABEL,
  pluginThreadLabel,
  useThreadLabelers,
} from "./thread-labels";

const session = {} as RelaySession;
const labeler = (
  id: string,
  label: ThreadLabeler["label"],
  subscribe: ThreadLabeler["subscribe"] = () => () => {},
): Contribution<ThreadLabeler> => ({
  id,
  title: id,
  label,
  subscribe,
  key: `p/${id}`,
  pluginId: "p",
  revision: "r",
});

describe("thread labels", () => {
  it("cleans a label to one line and cuts it to the tab length", () => {
    expect(cleanThreadLabel("  Launch\n\tplan\u202e ")).toBe("Launch plan");
    expect(cleanThreadLabel("\u2066 \n")).toBeUndefined();
    expect(cleanThreadLabel(42)).toBeUndefined();
    const long = cleanThreadLabel("é".repeat(200));
    expect([...(long ?? "")]).toHaveLength(MAX_THREAD_LABEL);
    expect(long?.endsWith("…")).toBe(true);
  });

  it("takes the first non-blank answer and skips a throwing labeler", () => {
    const seen: string[] = [];
    const labelers = [
      labeler("broken", () => {
        throw new Error("boom");
      }),
      labeler("blank", () => "  "),
      labeler("named", (_s, channel, root) => {
        seen.push(`${channel} ${root}`);
        return "Release plan";
      }),
      labeler("later", () => "Never asked"),
    ];
    expect(pluginThreadLabel(labelers, session, "c", "r")).toBe("Release plan");
    expect(seen).toEqual(["c r"]);
    expect(pluginThreadLabel([], session, "c", "r")).toBeUndefined();
  });

  it("re-renders when a labeler says its labels changed, and stops listening on unmount", () => {
    let notify = () => {};
    let listening = 0;
    let name = "First";
    const reader = {
      snapshot: () => [
        labeler(
          "titles",
          () => name,
          (_s, listener) => {
            listening += 1;
            notify = listener;
            return () => {
              listening -= 1;
            };
          },
        ),
      ],
      subscribe: () => () => {},
    };
    const stable = reader.snapshot();
    const stableReader = { ...reader, snapshot: () => stable };
    function Tab() {
      const { labelers } = useThreadLabelers(stableReader, session);
      return <span>{pluginThreadLabel(labelers, session, "c", "r")}</span>;
    }
    const view = render(<Tab />);
    expect(view.container.textContent).toBe("First");
    expect(listening).toBe(1);
    name = "Second";
    act(() => notify());
    expect(view.container.textContent).toBe("Second");
    view.unmount();
    expect(listening).toBe(0);
  });

  it("orders labelers by contribution key, not by when they registered", () => {
    const later = { ...labeler("b", () => "From b"), key: "p/b" };
    const earlier = { ...labeler("a", () => "From a"), key: "p/a" };
    const registered = [later, earlier];
    const reader = { snapshot: () => registered, subscribe: () => () => {} };
    function Tab() {
      const { labelers } = useThreadLabelers(reader, session);
      return <span>{pluginThreadLabel(labelers, session, "c", "r")}</span>;
    }
    expect(render(<Tab />).container.textContent).toBe("From a");
  });

  it("reads labels again once subscribed, catching a change it was never told about", () => {
    let name = "Before";
    const registered = [
      labeler(
        "titles",
        () => name,
        () => {
          // The plugin's read lands while the host subscribes, and it sends
          // no notice of its own.
          name = "After";
          return () => {};
        },
      ),
    ];
    const reader = { snapshot: () => registered, subscribe: () => () => {} };
    function Tab() {
      const { labelers } = useThreadLabelers(reader, session);
      return <span>{pluginThreadLabel(labelers, session, "c", "r")}</span>;
    }
    expect(render(<Tab />).container.textContent).toBe("After");
  });

  it("subscribes only while some thread tab needs a label", () => {
    let listening = 0;
    const registered = [
      labeler(
        "titles",
        () => "Name",
        () => {
          listening += 1;
          return () => {
            listening -= 1;
          };
        },
      ),
    ];
    const reader = { snapshot: () => registered, subscribe: () => () => {} };
    function Tabs({ active }: { active: boolean }) {
      useThreadLabelers(reader, session, active);
      return null;
    }
    const view = render(<Tabs active={false} />);
    expect(listening).toBe(0);
    view.rerender(<Tabs active />);
    expect(listening).toBe(1);
    view.rerender(<Tabs active={false} />);
    expect(listening).toBe(0);
  });
});
