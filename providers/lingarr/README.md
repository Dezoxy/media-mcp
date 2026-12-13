# Lingarr 1.5.0 guarded translation patch

`guarded.patch` targets upstream Lingarr release `1.5.0`, commit
`1d451c69466630ae4a4dffc17d3abd6e2939d6bc`. It adds the provider endpoints
used by media-mcp for guarded start and retry.

From a clean checkout of the upstream release commit, verify and apply the
patch. Set `patch` to its absolute path in your media-mcp checkout.

```sh
git switch --detach 1d451c69466630ae4a4dffc17d3abd6e2939d6bc
git apply --check "$patch"
git apply "$patch"
```

Run the Linux server suite with the .NET 10 SDK.

```sh
docker run --rm -v "$PWD:/src" -w /src mcr.microsoft.com/dotnet/sdk:10.0 \
  dotnet test Lingarr.Server.Tests/Lingarr.Server.Tests.csproj
```

The guarded tests use mocked OpenAI responses and real temporary files on Linux.

## Setup

1. Set OpenAI as Lingarr's primary translation service and configure its usual
   OpenAI API key and model. The selected model must support Chat Completions
   with Structured Outputs.
2. Set `GUARDED_TRANSLATION_SOURCE_LANGUAGE` and
   `GUARDED_TRANSLATION_TARGET_LANGUAGE` to two distinct lowercase codes,
   each two or three ASCII letters. Missing or invalid settings keep the
   endpoints disabled.
3. Give media-mcp an authorized Lingarr `X-Api-Key`. On an isolated test title,
   verify a successful preview, execution, and rejection when the destination
   already exists. Verify support for hard links on the deployed media
   filesystem.

## Limits

- A start resolves a Lingarr movie or episode ID. A retry resolves a terminal
  file translation request with the same language pair, original source, and
  no recorded output. Retry translates it from scratch.
- The source is `<video basename>.<source language>.srt` beside the indexed
  video. The video may be a symlink with a visible target. Subtitle and
  directory links are rejected. Only the subtitle is read.
- Preview reports the OpenAI model without making a provider request.
  Execution binds the selected instance, credential, model, languages, and
  file scope to the preview. It sends subtitle text and language codes to
  OpenAI in one billed request using the primary instance's credentials.
- The model must fit the complete subtitle and translation in one request.
  The source is limited to 256 KiB and 2,500 cues, and the response to 1 MiB.
  The 70-second request deadline includes up to 65 seconds for OpenAI.
  Failed, incomplete, or invalid responses prevent publication.
- Output uses an atomic create-only hard link beside the source. Keep that
  directory writable only by trusted local processes. The guard covers its
  own writes, and existing Lingarr workflows retain their original behavior.
- Execution is synchronous, with one guarded operation per Lingarr process.
  It produces no translation queue record. A lost HTTP response leaves the
  outcome unknown until the target is inspected.
