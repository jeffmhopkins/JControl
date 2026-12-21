<!-- @doc
id = "DESIGN-GUI"
title = "GUI decisions"
kind = "design"
status = "active"
review_every = "180d"
-->

# GUI decisions

> How JControl's window, tray menu and prompts look, as the maintainer chose them from
> mockups. Code that follows one cites it as `docs/design/gui-decisions.md, decision <n>`.

How the GUI looks is the maintainer's call ([PRODUCT › Look and feel](../PRODUCT.md#look)):
each screen is mocked up first, and the option they pick is built. The mockups themselves
stayed outside the repo; this page records what was picked. The code that draws each screen
is described in the [jcontrol crate doc](../crates/jcontrol.md#overview).

<a id="look"></a>
## The look
<!-- @section
-->

1. **Direction C, "Friendly".** Figtree type, rounded cards and pill buttons, and an icon
   rail to move between pages. Each PC has its own colour everywhere it appears: the layout,
   the tray, lists and transfers.
2. **The same look on every OS.** Only the title bar and where the tray sits follow the OS.
3. **Fingerprints** show as eight hex characters in two groups, plus four colour squares
   derived from the same fingerprint.
4. **Light or dark** follows the OS, with an Appearance setting to choose (System, Light,
   Dark).

<a id="behaviour"></a>
## Pages and behaviour
<!-- @section
-->

5. **File transfers are seamless:** no prompt and no pop-up. Progress shows as a ring on the
   tray icon and on the Transfers page, with Cancel.
6. **Tray clicks:** a left click opens the settings window; a right click shows the menu.
7. **The Layout editor** draws every monitor to scale from its real resolution and
   orientation, so portrait monitors stand tall. Dragging a monitor moves its whole PC, since
   each OS arranges its own monitors, and it snaps to the nearest edge of another PC's
   monitor. The edges where the pointer crosses are highlighted and listed with how many
   pixels cross; on the rest of a longer edge the pointer stops. Hovering simulates the
   pointer and names the monitor under it.
8. **Where the window opens.** Once a PC is paired, the window (from a left click or
   **Settings…**) opens on **Pairing**, where every pairing is shown expanded: status, OS,
   address, fingerprint, **Arrange in layout** and **Remove**. With no pairings it opens on
   **This PC**. Once a PC is paired the rail reads Layout, Pairing, This PC, Transfers, MCP,
   About; before that, Pairing, This PC, Layout and the rest.
9. **The agent screens:** the MCP page, the agent pairing prompt, and the "Agent in control"
   banner with an accent dot on the tray icon.

<a id="later"></a>
## Later picks
<!-- @section
-->

10. **The tray menu is the OS's own menu**, not one drawn by JControl.
11. **Ubuntu's first-start page** explains the two questions the desktop asks before
    JControl may use the mouse and keyboard, and asks each only when its button is pressed.
12. **Sharing paused:** a "Sharing is paused" card at the top of every page, with
    **Resume**.
13. **Copied files over 2 GiB:** a greyed line in the tray menu under the status, "Copied
    files over 2 GiB weren't sent. Drag them instead.", repeated in the tooltip, until the
    next copy.
14. **Mouse Without Borders:** while it runs on a Windows PC, a card at the top of every page,
    styled like "Sharing is paused", says the two fight over the pointer and to turn it off in
    PowerToys. It has no button and goes away by itself.
15. **One-click update:** a Version row on This PC whose button goes from **Check for
    updates** to **Update to <version>** to a progress bar, and the same as a line in the tray
    menu.
16. **About** is its own page in the rail, with the same Version row, which checks only when
    pressed, and links to the source code and release notes.
17. **The MCP activity log** stays inside its card: an agent's name keeps one line, cut short
    with "…" and shown whole on hover, and a long entry wraps under itself.
18. **Agents on other machines:** the two "where it runs from" switches have their own card,
    **Where agents may connect from**. The pairing prompt names the machine and its address
    with "Another machine on your network, not one of your PCs", and the banner names the
    machine too.
19. **Paired agents** are listed on **Pairing** in one card with a row per agent, as the MCP
    page lists them, and on **Layout** each agent is a badge under the monitors of the PC it
    runs on; agents on machines outside the layout are named on a line under the drawing.
20. **On a Mac,** a **Permissions** page has one card with a row per permission, each tagged
    with what it is for, such as "Needed" or "For agents", with **Open System Settings** beside each missing one. A
    pairing between a Mac and another PC has its own **Swap Command and Ctrl** row.
