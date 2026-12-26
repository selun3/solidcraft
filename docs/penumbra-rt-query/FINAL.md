
## Report what the job prepared

In the experimental desktop build, poll `render.status` with the full job
ID returned by `render.start`. The optional top-level field
`prepared_traversal` describes the path actually bound after successful
preparation. Keep it with that job ID, including when displaying a retained
result. A newer job on the same host can make a different choice.

| Value | Meaning for this job |
| --- | --- |
| Absent | Preparation has yet to report a path, or this executor does not report one. |
| `compute_bvh` | Penumbra prepared compute traversal. This includes ordinary requests and recoverable query fallbacks. |
| `ray_query_triangles` | Penumbra prepared ray queries over triangles. |
| `ray_query_leaves` | Penumbra prepared ray queries over leaf bounds and checks the candidate triangles itself. |

The query variants can replay ambiguous rays in compute. The field says
nothing about how many rays reached hardware, whether the job submitted a
dispatch, or whether the output completed. Use progress and the result
receipt for completion. Cancellation after preparation retains the field.
A regrade has no new traversal. Neither the queue summary nor preflight
predicts this choice. Device availability and traversal are separate.

No renderer preference, GPU feature, or default changes with this report.
