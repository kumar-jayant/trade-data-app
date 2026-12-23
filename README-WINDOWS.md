# Trade Data 3.2.2 for Windows

Close Trade Data, back up its data folder, and extract the ZIP into a new folder. Start `trade_data_app.exe`. The app uses your existing data folder and Android/Cloudflare pairing.

Open **Command Console**. Enter `help` or a command followed by a JSON object, such as `company.list {"limit":5,"fields":["id","name"]}`. The console and MCP use the same command handler.

To connect a local AI tool, allow the data categories you want, select **Start local MCP connection**, and copy the endpoint and connection token. In your MCP client use Streamable HTTP and send the token as an Authorization Bearer credential. The token and endpoint are regenerated each time you start a connection. Disconnect MCP to end access.

The initial endpoint is private to the computer. A supported ChatGPT workspace needs an authorized Secure MCP Tunnel to reach it. See [ChatGPT custom MCP setup](https://help.openai.com/en/articles/12584461-connecting-custom-mcp-servers-in-chatgpt).

For enrichment, configure Obscura in **Settings → Enrichment browser** and see [ENRICHMENT.md](ENRICHMENT.md). If you use a verified process-scoped intermediate certificate, start this executable using your existing `SSL_CERT_FILE` configuration.
