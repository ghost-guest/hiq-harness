// HIQ official Go plugin example.
//
// The plugin is a standalone MCP stdio process. Dima starts it from
// `mcp.json`; the wire protocol and tool schema are provided by
// modelcontextprotocol/go-sdk. No Node, FFI or CGO is involved.

package main

import (
	"context"
	"fmt"
	"os"

	"github.com/modelcontextprotocol/go-sdk/mcp"
)

type echoInput struct {
	Text string `json:"text" jsonschema:"text to return unchanged"`
}

type echoOutput struct {
	Text    string `json:"text"`
	Runtime string `json:"runtime"`
}

type infoOutput struct {
	Name     string `json:"name"`
	Version  string `json:"version"`
	Runtime  string `json:"runtime"`
	Protocol string `json:"protocol"`
}

func main() {
	server := mcp.NewServer(&mcp.Implementation{
		Name:    "hiq-echo-go",
		Version: "0.1.0",
	}, &mcp.ServerOptions{
		Instructions: "HIQ official Go MCP plugin",
	})

	mcp.AddTool(server, &mcp.Tool{
		Name:        "echo",
		Description: "Echo text unchanged. Used to verify that HIQ loaded a Go MCP plugin.",
	}, func(_ context.Context, _ *mcp.CallToolRequest, input echoInput) (*mcp.CallToolResult, echoOutput, error) {
		return nil, echoOutput{Text: input.Text, Runtime: "go"}, nil
	})

	mcp.AddTool(server, &mcp.Tool{
		Name:        "hiq_plugin_info",
		Description: "Report the plugin name, version and runtime.",
	}, func(_ context.Context, _ *mcp.CallToolRequest, _ struct{}) (*mcp.CallToolResult, infoOutput, error) {
		return nil, infoOutput{
			Name:     "hiq-echo-go",
			Version:  "0.1.0",
			Runtime:  "go",
			Protocol: "mcp-stdio",
		}, nil
	})

	if err := server.Run(context.Background(), &mcp.StdioTransport{}); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

