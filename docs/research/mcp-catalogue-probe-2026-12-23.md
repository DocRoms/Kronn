# MCP catalogue: does each server start? (2026-12-23)

KT-2625. Every server the catalogue starts or calls was asked to initialize once,
on an ARM64 Mac running Docker, with fake values and no account:

```
scripts/probe-mcp-catalogue.py --seconds 40 --kronn-image kronn-backend:latest
```

An answer proves that the package exists, starts and speaks the protocol. It
proves neither the credentials nor the tools. For a remote server the check stops
at its sign-in request.

Of 52 entries, 37 answered and 6 asked for a sign-in. The other 9 were not checked:
the container lacks what they need, so this pass says nothing about them, except
where the line names another check.

| Entry | Launch | Result |
|---|---|---|
| mcp-github | `npx -y @modelcontextprotocol/server-github` | answered |
| mcp-gitlab | `glab mcp serve` | answered |
| mcp-postgres | `npx -y @toolbox-sdk/server@1.21.0 --prebuilt postgres --stdio` | not checked: Google publishes no Linux ARM64 build; answered on `linux/amd64` against a throwaway PostgreSQL 17 |
| mcp-mysql | `npx -y @benborla29/mcp-server-mysql` | answered |
| mcp-sqlite | `uvx --with mcp<2 mcp-server-sqlite` | answered |
| mcp-redis | `uvx --from redis-mcp-server@0.5.1 redis-mcp-server` | answered |
| mcp-mongodb | `npx -y mongodb-mcp-server` | answered |
| mcp-cloudflare | `https://mcp.cloudflare.com/mcp` | asks for a sign-in |
| mcp-aws-cloudwatch | `uvx awslabs.cloudwatch-mcp-server@0.3.2` | answered |
| mcp-aws-api | `uvx awslabs.aws-api-mcp-server@1.6.1` | answered |
| mcp-docker | `uvx mcp-server-docker` | not checked: no Docker socket in the container |
| mcp-kubernetes | `npx -y kubernetes-mcp-server@0.2.0` | not checked: no kubeconfig in the container |
| mcp-brave-search | `npx -y @modelcontextprotocol/server-brave-search` | answered |
| mcp-fetch | `uvx mcp-server-fetch` | answered |
| mcp-sentry | `npx -y @sentry/mcp-server` | answered |
| mcp-grafana | `uvx mcp-grafana` | answered |
| mcp-slack | `npx -y @modelcontextprotocol/server-slack` | answered |
| mcp-linear | `https://mcp.linear.app/mcp` | asks for a sign-in |
| mcp-atlassian | `uvx mcp-atlassian` | answered |
| mcp-figma | `npx -y figma-developer-mcp --stdio` | answered |
| mcp-drawio | `npx -y @drawio/mcp@1.15.2` | answered |
| mcp-filesystem | `npx -y @modelcontextprotocol/server-filesystem` | answered |
| mcp-chrome-devtools | `npx -y chrome-devtools-mcp@1.17.0 --isolated --no-usage-statistics` | answered |
| mcp-playwright | `npx -y @playwright/mcp@0.0.88 --browser chromium --isolated` | answered |
| mcp-context7 | `npx -y @upstash/context7-mcp@4.7.3` | answered |
| mcp-stripe | `https://mcp.stripe.com` | asks for a sign-in |
| mcp-notion | `npx -y @notionhq/notion-mcp-server` | answered |
| mcp-supabase | `npx -y @supabase/mcp-server-supabase@0.19.0` | answered |
| mcp-ahrefs | `npx -y @ahrefs/mcp` | answered |
| mcp-git | `uvx mcp-server-git` | not checked: no Git in the container |
| mcp-resend | `npx -y resend-mcp` | answered |
| mcp-memory | `npx -y @modelcontextprotocol/server-memory` | answered |
| mcp-qdrant | `uvx mcp-server-qdrant` | not checked: refuses the fake embedding model; answered with a real model name |
| mcp-sequential-thinking | `npx -y @modelcontextprotocol/server-sequential-thinking` | answered |
| mcp-browserbase | `npx -y @browserbasehq/mcp-server-browserbase` | answered |
| mcp-azure | `npx -y @azure/mcp@4.0.0-beta.14 server start` | answered |
| mcp-exa | `npx -y exa-mcp-server` | answered |
| mcp-perplexity | `npx -y @perplexity-ai/mcp-server` | answered |
| mcp-datagouv | `http://localhost:8000/sse` | not checked: a server the owner starts on this machine |
| mcp-firecrawl | `npx -y firecrawl-mcp` | answered |
| mcp-e2b | `npx -y @e2b/mcp-server` | answered |
| mcp-gcloud | `npx -y @google-cloud/gcloud-mcp@0.5.3` | not checked: needs the gcloud CLI, as its help text says |
| mcp-bigquery | `npx -y @toolbox-sdk/server@1.21.0 --prebuilt bigquery --stdio` | not checked: no Linux ARM64 build; on `linux/amd64` it starts, then asks for a Google Cloud account |
| mcp-google-analytics | `uvx analytics-mcp` | answered |
| mcp-neon | `https://mcp.neon.tech/mcp` | asks for a sign-in |
| mcp-datadog | `https://mcp.datadoghq.com/v1/mcp` | asks for a sign-in |
| mcp-fastly | `fastly-mcp` | answered |
| mcp-tavily | `npx -y tavily-mcp@0.2.22` | answered |
| mcp-google-colab | `uvx --from git+https://github.com/googlecolab/colab-mcp colab_mcp` | not checked: no Git in the container to fetch it |
| mcp-sonarqube | `docker run --init -i --rm -e SONARQUBE_TOKEN -e SONARQUBE_ORG -e SONARQUBE_URL mcp/sonarqube` | answered |
| mcp-terraform | `docker run --init -i --rm -e TFE_TOKEN hashicorp/terraform-mcp-server` | answered |
| mcp-vercel | `https://mcp.vercel.com` | asks for a sign-in |
