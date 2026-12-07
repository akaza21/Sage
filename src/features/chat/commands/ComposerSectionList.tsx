import { Fragment } from "react";
import type { AvailableAcpCommand } from "../../../services/acpCommandsDesktop";
import type { ComposerMenuSection } from "./composerMenuSections";
import { composerMenuRow } from "./composerMenuRow";
import { SlashCommandIcon } from "./composerMenuRow";

export function ComposerMenuSections({
  sections,
  disabled,
  onPick,
}: {
  sections: readonly ComposerMenuSection[];
  disabled: boolean;
  onPick: (command: AvailableAcpCommand, input: string) => void;
}) {
  return sections.map((section) => (
    <div key={section.id} role="group" aria-label={section.label}>
      <p className="menu-group-label composer__add-heading" aria-hidden="true">
        {section.label}
      </p>
      {section.groups.map((group, index) => (
        <div
          key={group.label ?? index}
          role={group.label ? "group" : undefined}
          aria-label={group.label}
        >
          {group.label ? (
            <p className="menu-group-label" aria-hidden="true">
              {group.label}
            </p>
          ) : null}
          {group.rows.map((row) => (
            <Fragment key={`${row.kind}:${row.id}`}>
              {row.kind === "native"
                ? row.content
                : composerMenuRow(
                    {
                      disabled,
                      "data-slash-command": "true",
                      "aria-label": `/${row.command.name}`,
                      onClick: () => onPick(row.command, ""),
                    },
                    {
                      icon: <SlashCommandIcon name={row.command.name} />,
                      text: `/${row.command.name}`,
                      hint: row.command.inputHint,
                      description: row.command.description ?? undefined,
                    },
                  )}
            </Fragment>
          ))}
        </div>
      ))}
      {section.more ? (
        <p className="menu-empty">and {section.more} more, type to search</p>
      ) : null}
    </div>
  ));
}
