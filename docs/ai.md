# Quick AI

Quick AI is off by default. Install `curl` and choose **one** provider in
`~/.aerocast.toml`. Preference values are strings. Missing or invalid provider
settings hide the command.

## Local Ollama

Start Ollama and choose an installed local model (`ollama list`).

```toml
[plugins."builtin.ai"]
enabled = true

[plugins."builtin.ai".preferences]
provider = "ollama"
model = "llama3.2"
chat = "true"
```

AeroCast posts to `http://127.0.0.1:11434/api/chat` only. Omit `endpoint`
for this provider. Ollama controls how the selected model runs.

## OpenAI-compatible chat completions

```toml
[plugins."builtin.ai"]
enabled = true

[plugins."builtin.ai".preferences]
provider = "openai"
endpoint = "https://your-provider.example/v1/chat/completions"
model = "your-model"
```

Replace the example with your provider's **full HTTPS URL** and model ID.
Use a URL without credentials, query or fragment. Set `AEROCAST_AI_KEY` in
the environment that starts the AeroCast daemon and restart it. The key is
read on submission and sent as a Bearer token to that endpoint. Keep it out
of TOML. Requests bypass proxy environment variables and do not follow
redirects.

## Send a prompt

Open **Quick AI**, type a prompt, check the destination and press Enter on
**Send as New Prompt**. Typing and opening the command make no requests.
The answer opens in a detail view. Requests time out after 60 seconds.
Leaving or editing the search can cancel a request but cannot recall data
already submitted.

By default, each request contains just the new prompt. Set `chat = "true"`
to keep the latest six question/answer pairs in memory. Return to Quick AI,
type another prompt and select **Send Follow-up** to include those turns.
**Send as New Prompt** starts over after a successful answer. Empty the
prompt to review answers locally or choose **Clear Chat**. Locking the
session, reloading configuration, or restarting the daemon clears the
conversation. Clearing it does not affect the provider's own retention policy.
