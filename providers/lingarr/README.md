# Native Lingarr integration

Use the official Lingarr image and the existing OpenAI configuration.
No custom build, separate translation service or database migration is
required. Keep the model, prompts, batch settings and OpenAI key in
Lingarr. Configure Bazarr to use Lingarr as its translation service.

Media MCP submits translation requests to Bazarr. Bazarr reads the source
subtitle and sends the text to Lingarr's native `/api/translate/content`
endpoint. Lingarr uses its configured provider. Check the provider before
enabling the actions. Media MCP cannot enforce the upstream model or a
per-job cost ceiling. Failed attempts and explicit retries can incur charges.

Keep the Bazarr to Lingarr timeout long enough for a full translation.
Test an isolated title with the intended language pair before rollout.
Media MCP's existing Lingarr queue diagnostics and cancellation action
operate on Lingarr requests. They do not control the Bazarr job queue.
