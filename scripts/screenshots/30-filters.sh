# Sidebar narrowed to one project, picked in the project filter's list, with
# the Ended state chip switched on.
caption="Filters"
alt="One project picked in the project filter and the Ended chip active, showing only that project's sessions"
start_args=(--showcase)

shot() {
    click_label ChoiceChips::chip-touch Groups
    "$agent" click AppWindow::project-touch >/dev/null || die "click on the project filter failed"
    click_label SearchSelectBase::row-touch pohunek-companion
    click_label ChoiceChips::chip-touch Ended
    wait_label release-notes-0.1.2
}
