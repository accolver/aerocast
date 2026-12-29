# Todoist

Enable the provider in `~/.aerocast.toml`:

```toml
[plugins."builtin.todoist"]
enabled = true
```

Reload AeroCast, run **Connect Todoist**, paste your personal API token from
Todoist → Settings → Integrations → Developer, then choose **Test & Connect**.
AeroCast verifies the token with `GET /api/v1/user` before saving it in the
encrypted extension-secret store protected by the OS keychain. The field is
masked and never prefilled. Use the command’s action panel to **Test Connection**
or **Disconnect Todoist**. Disconnect removes the local credential.

For unattended setup, `AEROCAST_TODOIST_TOKEN` or `TODOIST_API_TOKEN` in the
daemon environment takes precedence over the saved credential, in that order.
Remove both variables and restart AeroCast to manage the stored token. Keep
tokens out of TOML. The provider uses the system `curl`.

- **Quick Add Task** (`builtin.todoist:quick-add`) opens an empty single-line
  form. Try `Call Sam tomorrow at 10 #Work @phone p1`. Return sends the full
  line to [Todoist Quick Add](https://developer.todoist.com/api/v1/)
  (`POST /api/v1/tasks/quick`). Todoist interprets dates, labels and projects.
  If you haven’t connected, setup opens above the draft. After connecting,
  press Return again to send the task.
- **Create Task** (`builtin.todoist:create-task`) takes a title, optional due
  date in words and optional description (`POST /api/v1/tasks`).
- **My Tasks** (`builtin.todoist:my-tasks`) and **Search Todoist**
  (`builtin.todoist:search`) fetch up to 500 active tasks on opening. Filter
  titles locally and press Return to open a task in Todoist. Reopen to refresh.

### Task actions

Select a task in **My Tasks** or **Search Todoist** and open Actions:

- **Complete Task** asks for confirmation before closing the selected task
  (`POST /api/v1/tasks/{id}/close`). Todoist advances recurring tasks to the
  next occurrence.
- **Reschedule Task** opens a date picker. Choose a date or enter `YYYY-MM-DD`
  and submit to update `due_date` (`POST /api/v1/tasks/{id}`). This sets a
  date without a time.
- **Filter by Label** opens a label picker. Open Actions there to select a
  label or **Show All Labels**. You can also type an exact label like `@work`
  in the task search box. Filtering uses the loaded tasks and stays local.

Reopening the list invalidates old task actions and reschedule forms. If a
change cannot be confirmed, check Todoist before trying again.

Opening Quick Add and typing are local. Escape cancels. Submission runs on a
worker and only contacts `api.todoist.com` over HTTPS. Errors leave the draft
in the form. There are no automatic retries. If you cancel after sending or
the connection drops, check Todoist before submitting again: the task might
already exist.
