use crate::agent::{McpConfigScope, McpServerEntry, McpTransport, parse_mcp_config_json};
use crate::skills_marketplace::url_encode_query;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

pub const MCP_REGISTRY_API_BASE_URL: &str = "https://registry.modelcontextprotocol.io/v0.1";
const HTTP_CONNECT_TIMEOUT_SECS: &str = "8";
const HTTP_MAX_TIME_SECS: &str = "20";
const REGISTRY_CACHE_TTL_SECS: u64 = 15 * 60;

/// Target OMP `mcp.json` scope for installing/removing an MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OmpMcpScope {
    /// `~/.omp/agent/mcp.json` (shared across all OMP sessions).
    #[default]
    Global,
    /// `<project>/.omp/mcp.json` (scoped to the active project workspace).
    Project,
}

impl OmpMcpScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Global => "Global",
            Self::Project => "Project",
        }
    }
}

/// High-level functional category for MCP servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum McpCategory {
    CodeAndGit,
    IssuesAndDocs,
    CloudAndData,
    BrowserAndWeb,
    DesignAndMedia,
    LocalTools,
    Community,
}

impl McpCategory {
    pub const ALL: &[Self] = &[
        Self::CodeAndGit,
        Self::IssuesAndDocs,
        Self::CloudAndData,
        Self::BrowserAndWeb,
        Self::DesignAndMedia,
        Self::LocalTools,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::CodeAndGit => "Code & Git",
            Self::IssuesAndDocs => "Issues & Docs",
            Self::CloudAndData => "Cloud & Data",
            Self::BrowserAndWeb => "Browser & Web",
            Self::DesignAndMedia => "Design & Media",
            Self::LocalTools => "Local Tools",
            Self::Community => "Community",
        }
    }

    pub fn id_key(self) -> &'static str {
        match self {
            Self::CodeAndGit => "code-git",
            Self::IssuesAndDocs => "issues-docs",
            Self::CloudAndData => "cloud-data",
            Self::BrowserAndWeb => "browser-web",
            Self::DesignAndMedia => "design-media",
            Self::LocalTools => "local-tools",
            Self::Community => "community",
        }
    }
}

/// A configurable environment variable, HTTP header, or CLI argument declared by an MCP server.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpConfigField {
    pub name: String,
    pub description: String,
    pub is_required: bool,
    pub is_secret: bool,
    pub default_value: Option<String>,
    pub kind: McpConfigFieldKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpConfigFieldKind {
    EnvVar,
    Header,
    PackageArg,
}

/// One concrete installable transport option for an MCP server.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpTransportOption {
    /// Human label (e.g. `"Remote HTTP"`, `"Remote SSE"`, `"npm (npx)"`, `"PyPI (uvx)"`, `"Docker"`).
    pub label: String,
    /// Concrete transport command/args or URL template.
    pub transport: McpTransport,
    /// Optional package identifier (e.g. `@playwright/mcp`).
    pub package_identifier: Option<String>,
    /// Required/optional config fields for this transport.
    pub fields: Vec<McpConfigField>,
}

/// Normalized MCP server listing from Featured catalog or the official MCP Registry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpMarketplaceEntry {
    /// Canonical registry name (e.g. `"app.linear/linear"` or `"io.github.github/github-mcp-server"`).
    pub id: String,
    /// Short config key written into `mcpServers` (e.g. `"linear"`, `"github"`, `"playwright"`).
    pub server_key: String,
    /// Display title (e.g. `"Linear"`, `"GitHub"`).
    pub title: String,
    /// Concise capability description.
    pub description: String,
    /// Package/server version string.
    pub version: String,
    /// Functional category.
    #[serde(skip)]
    pub category: Option<McpCategory>,
    /// Official / featured flag.
    pub is_featured: bool,
    /// Optional website URL.
    pub website_url: Option<String>,
    /// Optional repository URL.
    pub repository_url: Option<String>,
    /// Available transport installation options (ordered by preference).
    pub transports: Vec<McpTransportOption>,
}

impl McpMarketplaceEntry {
    pub fn primary_transport(&self) -> Option<&McpTransportOption> {
        self.transports.first()
    }

    pub fn primary_transport_badge(&self) -> &'static str {
        match self.primary_transport().map(|t| &t.transport) {
            Some(McpTransport::Http { .. }) => "http",
            Some(McpTransport::Sse { .. }) => "sse",
            Some(McpTransport::Stdio { .. }) => "stdio",
            None => "mcp",
        }
    }

    pub fn is_remote(&self) -> bool {
        self.transports
            .iter()
            .any(|t| matches!(t.transport, McpTransport::Http { .. } | McpTransport::Sse { .. }))
    }

    pub fn is_local_stdio(&self) -> bool {
        self.transports
            .iter()
            .any(|t| matches!(t.transport, McpTransport::Stdio { .. }))
    }

    pub fn effective_category(&self) -> McpCategory {
        if let Some(cat) = self.category {
            return cat;
        }
        infer_mcp_category(&self.id, &self.title, &self.description)
    }
}

/// Paginated response from the official MCP Registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpRegistryPage {
    pub servers: Vec<McpMarketplaceEntry>,
    pub next_cursor: Option<String>,
}

/// An installed MCP server discovered in OMP or companion configs, with file path for removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledMcpServer {
    pub entry: McpServerEntry,
    pub config_path: PathBuf,
    pub is_omp_managed: bool,
    pub env_keys: Vec<String>,
    pub header_keys: Vec<String>,
}

/// Outcome of writing an MCP server into OMP's `mcp.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpInstallOutcome {
    pub server_key: String,
    pub config_path: PathBuf,
    pub scope: OmpMcpScope,
}

/// Derives a clean, safe JSON key for `mcpServers` from a reverse-DNS registry name.
/// e.g. `"app.linear/linear"` -> `"linear"`, `"io.github.bytedance/mcp-server-filesystem"` -> `"filesystem"`.
pub fn derive_mcp_server_key(registry_name: &str) -> String {
    let tail = registry_name
        .rsplit('/')
        .next()
        .unwrap_or(registry_name)
        .trim()
        .to_ascii_lowercase();
    let stripped = tail
        .strip_prefix("mcp-server-")
        .or_else(|| tail.strip_prefix("server-"))
        .or_else(|| tail.strip_suffix("-mcp-server"))
        .or_else(|| tail.strip_suffix("-mcp"))
        .unwrap_or(&tail);
    let cleaned: String = stripped
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() || trimmed == "mcp" || trimmed == "server" {
        let fallback: String = registry_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        fallback.trim_matches('-').to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn infer_mcp_category(id: &str, title: &str, description: &str) -> McpCategory {
    let hay = format!("{id} {title} {description}").to_ascii_lowercase();
    if hay.contains("github")
        || hay.contains("gitlab")
        || hay.contains("git ")
        || hay.contains("sentry")
        || hay.contains("code")
        || hay.contains("repo")
        || hay.contains("pr ")
    {
        McpCategory::CodeAndGit
    } else if hay.contains("linear")
        || hay.contains("jira")
        || hay.contains("notion")
        || hay.contains("slack")
        || hay.contains("confluence")
        || hay.contains("atlassian")
        || hay.contains("context7")
        || hay.contains("docs")
    {
        McpCategory::IssuesAndDocs
    } else if hay.contains("postgres")
        || hay.contains("supabase")
        || hay.contains("neon")
        || hay.contains("sqlite")
        || hay.contains("database")
        || hay.contains("sql")
        || hay.contains("cloudflare")
        || hay.contains("vercel")
        || hay.contains("stripe")
        || hay.contains("aws")
    {
        McpCategory::CloudAndData
    } else if hay.contains("playwright")
        || hay.contains("browser")
        || hay.contains("puppeteer")
        || hay.contains("firecrawl")
        || hay.contains("fetch")
        || hay.contains("scrape")
        || hay.contains("search")
    {
        McpCategory::BrowserAndWeb
    } else if hay.contains("figma")
        || hay.contains("design")
        || hay.contains("image")
        || hay.contains("video")
        || hay.contains("blender")
        || hay.contains("canvas")
    {
        McpCategory::DesignAndMedia
    } else if hay.contains("filesystem")
        || hay.contains("memory")
        || hay.contains("sequential")
        || hay.contains("shell")
        || hay.contains("terminal")
    {
        McpCategory::LocalTools
    } else {
        McpCategory::Community
    }
}

// ============================================================================
// Curated Featured MCP Servers (gold-standard official servers ready immediately)
// ============================================================================

pub fn featured_mcp_servers() -> Vec<McpMarketplaceEntry> {
    vec![
        McpMarketplaceEntry {
            id: "com.github/github-mcp-server".into(),
            server_key: "github".into(),
            title: "GitHub".into(),
            description: "Official GitHub MCP server for repositories, issues, pull requests, code search, and Actions workflows.".into(),
            version: "official".into(),
            category: Some(McpCategory::CodeAndGit),
            is_featured: true,
            website_url: Some("https://github.com/github/github-mcp-server".into()),
            repository_url: Some("https://github.com/github/github-mcp-server".into()),
            transports: vec![
                McpTransportOption {
                    label: "Remote HTTP".into(),
                    transport: McpTransport::Http {
                        url: "https://api.githubcopilot.com/mcp/".into(),
                    },
                    package_identifier: None,
                    fields: vec![McpConfigField {
                        name: "Authorization".into(),
                        description: "Bearer token header (e.g. Bearer ghp_...)".into(),
                        is_required: false,
                        is_secret: true,
                        default_value: None,
                        kind: McpConfigFieldKind::Header,
                    }],
                },
                McpTransportOption {
                    label: "Docker (stdio)".into(),
                    transport: McpTransport::Stdio {
                        command: "docker".into(),
                        args: vec![
                            "run".into(),
                            "-i".into(),
                            "--rm".into(),
                            "-e".into(),
                            "GITHUB_PERSONAL_ACCESS_TOKEN".into(),
                            "ghcr.io/github/github-mcp-server".into(),
                        ],
                    },
                    package_identifier: Some("ghcr.io/github/github-mcp-server".into()),
                    fields: vec![McpConfigField {
                        name: "GITHUB_PERSONAL_ACCESS_TOKEN".into(),
                        description: "GitHub Personal Access Token with repo & read permissions.".into(),
                        is_required: true,
                        is_secret: true,
                        default_value: None,
                        kind: McpConfigFieldKind::EnvVar,
                    }],
                },
            ],
        },
        McpMarketplaceEntry {
            id: "app.linear/linear".into(),
            server_key: "linear".into(),
            title: "Linear".into(),
            description: "Find and manage issues, cycles, projects, and documents directly in your Linear workspace.".into(),
            version: "official".into(),
            category: Some(McpCategory::IssuesAndDocs),
            is_featured: true,
            website_url: Some("https://linear.app/docs/mcp".into()),
            repository_url: None,
            transports: vec![McpTransportOption {
                label: "Remote HTTP".into(),
                transport: McpTransport::Http {
                    url: "https://mcp.linear.app/mcp".into(),
                },
                package_identifier: None,
                fields: vec![],
            }],
        },
        McpMarketplaceEntry {
            id: "io.sentry/sentry-mcp".into(),
            server_key: "sentry".into(),
            title: "Sentry".into(),
            description: "Inspect production issues, stack traces, releases, and Seer root-cause analysis from Sentry.".into(),
            version: "official".into(),
            category: Some(McpCategory::CodeAndGit),
            is_featured: true,
            website_url: Some("https://mcp.sentry.dev".into()),
            repository_url: Some("https://github.com/getsentry/sentry-mcp".into()),
            transports: vec![McpTransportOption {
                label: "Remote HTTP".into(),
                transport: McpTransport::Http {
                    url: "https://mcp.sentry.dev/mcp".into(),
                },
                package_identifier: None,
                fields: vec![],
            }],
        },
        McpMarketplaceEntry {
            id: "com.context7/context7-mcp".into(),
            server_key: "context7".into(),
            title: "Context7 Docs".into(),
            description: "Up-to-date, version-specific documentation and code examples for libraries and frameworks directly in your prompt.".into(),
            version: "official".into(),
            category: Some(McpCategory::IssuesAndDocs),
            is_featured: true,
            website_url: Some("https://context7.com".into()),
            repository_url: Some("https://github.com/upstash/context7".into()),
            transports: vec![
                McpTransportOption {
                    label: "Remote HTTP".into(),
                    transport: McpTransport::Http {
                        url: "https://mcp.context7.com/mcp".into(),
                    },
                    package_identifier: None,
                    fields: vec![],
                },
                McpTransportOption {
                    label: "npm (npx)".into(),
                    transport: McpTransport::Stdio {
                        command: "npx".into(),
                        args: vec!["-y".into(), "@upstash/context7-mcp".into()],
                    },
                    package_identifier: Some("@upstash/context7-mcp".into()),
                    fields: vec![],
                },
            ],
        },
        McpMarketplaceEntry {
            id: "com.microsoft/playwright-mcp".into(),
            server_key: "playwright".into(),
            title: "Playwright".into(),
            description: "Browser automation powered by Playwright using structured accessibility snapshots for reliable web navigation and QA.".into(),
            version: "official".into(),
            category: Some(McpCategory::BrowserAndWeb),
            is_featured: true,
            website_url: Some("https://github.com/microsoft/playwright-mcp".into()),
            repository_url: Some("https://github.com/microsoft/playwright-mcp".into()),
            transports: vec![McpTransportOption {
                label: "npm (npx)".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@playwright/mcp@latest".into()],
                },
                package_identifier: Some("@playwright/mcp@latest".into()),
                fields: vec![],
            }],
        },
        McpMarketplaceEntry {
            id: "com.figma/figma-mcp".into(),
            server_key: "figma".into(),
            title: "Figma".into(),
            description: "Read Figma frames, components, design tokens, variables, and screenshots directly into coding agents.".into(),
            version: "official".into(),
            category: Some(McpCategory::DesignAndMedia),
            is_featured: true,
            website_url: Some("https://help.figma.com/hc/en-us/articles/32132100833559".into()),
            repository_url: None,
            transports: vec![McpTransportOption {
                label: "Remote HTTP".into(),
                transport: McpTransport::Http {
                    url: "https://mcp.figma.com/mcp".into(),
                },
                package_identifier: None,
                fields: vec![],
            }],
        },
        McpMarketplaceEntry {
            id: "com.notion/notion-mcp".into(),
            server_key: "notion".into(),
            title: "Notion".into(),
            description: "Search, read, create, and update Notion pages, databases, and comments from your agent.".into(),
            version: "official".into(),
            category: Some(McpCategory::IssuesAndDocs),
            is_featured: true,
            website_url: Some("https://developers.notion.com/docs/mcp".into()),
            repository_url: None,
            transports: vec![McpTransportOption {
                label: "Remote HTTP".into(),
                transport: McpTransport::Http {
                    url: "https://mcp.notion.com/mcp".into(),
                },
                package_identifier: None,
                fields: vec![],
            }],
        },
        McpMarketplaceEntry {
            id: "com.supabase/supabase-mcp".into(),
            server_key: "supabase".into(),
            title: "Supabase".into(),
            description: "Manage Supabase projects, run SQL queries, apply migrations, inspect logs, and generate TypeScript types.".into(),
            version: "official".into(),
            category: Some(McpCategory::CloudAndData),
            is_featured: true,
            website_url: Some("https://supabase.com/docs/guides/getting-started/mcp".into()),
            repository_url: Some("https://github.com/supabase-community/supabase-mcp".into()),
            transports: vec![
                McpTransportOption {
                    label: "Remote HTTP".into(),
                    transport: McpTransport::Http {
                        url: "https://mcp.supabase.com/mcp".into(),
                    },
                    package_identifier: None,
                    fields: vec![],
                },
                McpTransportOption {
                    label: "npm (npx)".into(),
                    transport: McpTransport::Stdio {
                        command: "npx".into(),
                        args: vec!["-y".into(), "@supabase/mcp-server-supabase@latest".into()],
                    },
                    package_identifier: Some("@supabase/mcp-server-supabase@latest".into()),
                    fields: vec![McpConfigField {
                        name: "SUPABASE_ACCESS_TOKEN".into(),
                        description: "Personal access token from your Supabase dashboard.".into(),
                        is_required: true,
                        is_secret: true,
                        default_value: None,
                        kind: McpConfigFieldKind::EnvVar,
                    }],
                },
            ],
        },
        McpMarketplaceEntry {
            id: "com.stripe/stripe-mcp".into(),
            server_key: "stripe".into(),
            title: "Stripe".into(),
            description: "Inspect customers, invoices, subscriptions, payment intents, and Stripe documentation.".into(),
            version: "official".into(),
            category: Some(McpCategory::CloudAndData),
            is_featured: true,
            website_url: Some("https://docs.stripe.com/mcp".into()),
            repository_url: Some("https://github.com/stripe/agent-toolkit".into()),
            transports: vec![McpTransportOption {
                label: "Remote HTTP".into(),
                transport: McpTransport::Http {
                    url: "https://mcp.stripe.com".into(),
                },
                package_identifier: None,
                fields: vec![],
            }],
        },
        McpMarketplaceEntry {
            id: "com.vercel/vercel-mcp".into(),
            server_key: "vercel".into(),
            title: "Vercel".into(),
            description: "Inspect deployments, build logs, projects, domains, and official Vercel docs.".into(),
            version: "official".into(),
            category: Some(McpCategory::CloudAndData),
            is_featured: true,
            website_url: Some("https://vercel.com/docs/mcp/vercel-mcp".into()),
            repository_url: None,
            transports: vec![McpTransportOption {
                label: "Remote HTTP".into(),
                transport: McpTransport::Http {
                    url: "https://mcp.vercel.com".into(),
                },
                package_identifier: None,
                fields: vec![],
            }],
        },
        McpMarketplaceEntry {
            id: "com.cloudflare/docs-mcp".into(),
            server_key: "cloudflare-docs".into(),
            title: "Cloudflare Docs".into(),
            description: "Search and retrieve up-to-date Cloudflare Workers, R2, D1, KV, and Zero Trust documentation.".into(),
            version: "official".into(),
            category: Some(McpCategory::CloudAndData),
            is_featured: true,
            website_url: Some("https://github.com/cloudflare/mcp-server-cloudflare".into()),
            repository_url: Some("https://github.com/cloudflare/mcp-server-cloudflare".into()),
            transports: vec![McpTransportOption {
                label: "Remote HTTP".into(),
                transport: McpTransport::Http {
                    url: "https://docs.mcp.cloudflare.com/mcp".into(),
                },
                package_identifier: None,
                fields: vec![],
            }],
        },
        McpMarketplaceEntry {
            id: "com.atlassian/atlassian-mcp".into(),
            server_key: "atlassian".into(),
            title: "Atlassian (Jira & Confluence)".into(),
            description: "Query Jira issues, sprint boards, and Confluence spaces via Atlassian's official remote MCP server.".into(),
            version: "official".into(),
            category: Some(McpCategory::IssuesAndDocs),
            is_featured: true,
            website_url: Some("https://www.atlassian.com/platform/remote-mcp-server".into()),
            repository_url: None,
            transports: vec![McpTransportOption {
                label: "Remote SSE".into(),
                transport: McpTransport::Sse {
                    url: "https://mcp.atlassian.com/v1/sse".into(),
                },
                package_identifier: None,
                fields: vec![],
            }],
        },
        McpMarketplaceEntry {
            id: "dev.firecrawl/firecrawl-mcp".into(),
            server_key: "firecrawl".into(),
            title: "Firecrawl".into(),
            description: "Scrape, crawl, search, and extract clean Markdown or structured JSON from any website.".into(),
            version: "official".into(),
            category: Some(McpCategory::BrowserAndWeb),
            is_featured: true,
            website_url: Some("https://docs.firecrawl.dev/mcp-server".into()),
            repository_url: Some("https://github.com/mendableai/firecrawl-mcp-server".into()),
            transports: vec![McpTransportOption {
                label: "npm (npx)".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "firecrawl-mcp".into()],
                },
                package_identifier: Some("firecrawl-mcp".into()),
                fields: vec![McpConfigField {
                    name: "FIRECRAWL_API_KEY".into(),
                    description: "API key from firecrawl.dev.".into(),
                    is_required: true,
                    is_secret: true,
                    default_value: None,
                    kind: McpConfigFieldKind::EnvVar,
                }],
            }],
        },
        McpMarketplaceEntry {
            id: "io.modelcontextprotocol/server-postgres".into(),
            server_key: "postgres".into(),
            title: "PostgreSQL".into(),
            description: "Read-only schema inspection and SQL query execution against a PostgreSQL database.".into(),
            version: "official".into(),
            category: Some(McpCategory::CloudAndData),
            is_featured: true,
            website_url: Some("https://github.com/modelcontextprotocol/servers".into()),
            repository_url: Some("https://github.com/modelcontextprotocol/servers".into()),
            transports: vec![McpTransportOption {
                label: "npm (npx)".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec![
                        "-y".into(),
                        "@modelcontextprotocol/server-postgres".into(),
                    ],
                },
                package_identifier: Some("@modelcontextprotocol/server-postgres".into()),
                fields: vec![McpConfigField {
                    name: "connection_url".into(),
                    description: "PostgreSQL connection URI (e.g. postgresql://localhost/mydb).".into(),
                    is_required: true,
                    is_secret: true,
                    default_value: Some("postgresql://localhost/postgres".into()),
                    kind: McpConfigFieldKind::PackageArg,
                }],
            }],
        },
        McpMarketplaceEntry {
            id: "io.modelcontextprotocol/server-filesystem".into(),
            server_key: "filesystem".into(),
            title: "Filesystem".into(),
            description: "Sandboxed local file reading, writing, searching, and directory operations scoped to allowed directories.".into(),
            version: "official".into(),
            category: Some(McpCategory::LocalTools),
            is_featured: true,
            website_url: Some("https://github.com/modelcontextprotocol/servers".into()),
            repository_url: Some("https://github.com/modelcontextprotocol/servers".into()),
            transports: vec![McpTransportOption {
                label: "npm (npx)".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec![
                        "-y".into(),
                        "@modelcontextprotocol/server-filesystem".into(),
                    ],
                },
                package_identifier: Some("@modelcontextprotocol/server-filesystem".into()),
                fields: vec![McpConfigField {
                    name: "allowed_dir".into(),
                    description: "Directory path the server is allowed to access.".into(),
                    is_required: true,
                    is_secret: false,
                    default_value: Some(".".into()),
                    kind: McpConfigFieldKind::PackageArg,
                }],
            }],
        },
        McpMarketplaceEntry {
            id: "io.modelcontextprotocol/server-memory".into(),
            server_key: "memory".into(),
            title: "Knowledge Graph Memory".into(),
            description: "Persistent local knowledge-graph memory storing entities, relations, and observations across agent sessions.".into(),
            version: "official".into(),
            category: Some(McpCategory::LocalTools),
            is_featured: true,
            website_url: Some("https://github.com/modelcontextprotocol/servers".into()),
            repository_url: Some("https://github.com/modelcontextprotocol/servers".into()),
            transports: vec![McpTransportOption {
                label: "npm (npx)".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@modelcontextprotocol/server-memory".into()],
                },
                package_identifier: Some("@modelcontextprotocol/server-memory".into()),
                fields: vec![],
            }],
        },
        McpMarketplaceEntry {
            id: "io.modelcontextprotocol/server-sequential-thinking".into(),
            server_key: "sequential-thinking".into(),
            title: "Sequential Thinking".into(),
            description: "Dynamic, reflective step-by-step problem decomposition and revision tool for complex reasoning tasks.".into(),
            version: "official".into(),
            category: Some(McpCategory::LocalTools),
            is_featured: true,
            website_url: Some("https://github.com/modelcontextprotocol/servers".into()),
            repository_url: Some("https://github.com/modelcontextprotocol/servers".into()),
            transports: vec![McpTransportOption {
                label: "npm (npx)".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec![
                        "-y".into(),
                        "@modelcontextprotocol/server-sequential-thinking".into(),
                    ],
                },
                package_identifier: Some("@modelcontextprotocol/server-sequential-thinking".into()),
                fields: vec![],
            }],
        },
        McpMarketplaceEntry {
            id: "io.modelcontextprotocol/server-fetch".into(),
            server_key: "fetch".into(),
            title: "Web Fetch".into(),
            description: "Fetch web pages and convert HTML into clean Markdown optimized for LLM consumption.".into(),
            version: "official".into(),
            category: Some(McpCategory::BrowserAndWeb),
            is_featured: true,
            website_url: Some("https://github.com/modelcontextprotocol/servers".into()),
            repository_url: Some("https://github.com/modelcontextprotocol/servers".into()),
            transports: vec![McpTransportOption {
                label: "PyPI (uvx)".into(),
                transport: McpTransport::Stdio {
                    command: "uvx".into(),
                    args: vec!["mcp-server-fetch".into()],
                },
                package_identifier: Some("mcp-server-fetch".into()),
                fields: vec![],
            }],
        },
    ]
}

// ============================================================================
// Official MCP Registry API Client & Parsing
// ============================================================================

#[derive(Debug, Deserialize)]
struct RawRegistryResponse {
    #[serde(default)]
    servers: Vec<RawRegistryServerWrap>,
    #[serde(default)]
    metadata: Option<RawRegistryMetadata>,
}

#[derive(Debug, Deserialize)]
struct RawRegistryMetadata {
    #[serde(default, rename = "nextCursor")]
    next_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawRegistryServerWrap {
    server: RawRegistryServer,
}

#[derive(Debug, Deserialize)]
struct RawRegistryServer {
    name: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default, rename = "websiteUrl")]
    website_url: Option<String>,
    #[serde(default)]
    repository: Option<RawRepository>,
    #[serde(default)]
    remotes: Vec<RawRemote>,
    #[serde(default)]
    packages: Vec<RawPackage>,
}

#[derive(Debug, Deserialize)]
struct RawRepository {
    #[serde(default)]
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawRemote {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    headers: Vec<RawKeyValueSpec>,
}

#[derive(Debug, Deserialize)]
struct RawPackage {
    #[serde(default, rename = "registryType")]
    registry_type: String,
    #[serde(default)]
    identifier: String,
    #[serde(default, rename = "runtimeHint")]
    runtime_hint: Option<String>,
    #[serde(default)]
    transport: Option<RawPackageTransport>,
    #[serde(default, rename = "environmentVariables")]
    environment_variables: Vec<RawKeyValueSpec>,
    #[serde(default, rename = "packageArguments")]
    package_arguments: Vec<RawPackageArg>,
}

#[derive(Debug, Deserialize)]
struct RawPackageTransport {
    #[serde(default, rename = "type")]
    kind: String,
}

#[derive(Debug, Deserialize)]
struct RawKeyValueSpec {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "isRequired")]
    is_required: bool,
    #[serde(default, rename = "isSecret")]
    is_secret: bool,
    #[serde(default)]
    default: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawPackageArg {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "isRequired")]
    is_required: bool,
    #[serde(default, rename = "isSecret")]
    is_secret: bool,
    #[serde(default)]
    default: Option<String>,
    #[serde(default)]
    value: Option<String>,
}

pub fn parse_mcp_registry_json(raw: &str) -> Result<McpRegistryPage> {
    let parsed: RawRegistryResponse =
        serde_json::from_str(raw).context("failed to parse official MCP Registry JSON")?;
    let mut seen_ids = HashSet::new();
    let mut servers = Vec::with_capacity(parsed.servers.len());

    for wrap in parsed.servers {
        let srv = wrap.server;
        if srv.name.trim().is_empty() || !seen_ids.insert(srv.name.clone()) {
            continue;
        }
        let mut transports = Vec::new();

        // 1. Remote HTTP / SSE transports
        for rem in srv.remotes {
            let url = rem.url.trim().to_string();
            if url.is_empty() {
                continue;
            }
            let kind_lower = rem.kind.to_ascii_lowercase();
            let (label, transport) = if kind_lower.contains("sse") {
                ("Remote SSE".to_string(), McpTransport::Sse { url })
            } else {
                ("Remote HTTP".to_string(), McpTransport::Http { url })
            };
            let fields = rem
                .headers
                .into_iter()
                .filter(|h| !h.name.trim().is_empty())
                .map(|h| McpConfigField {
                    name: h.name,
                    description: h.description.unwrap_or_default(),
                    is_required: h.is_required,
                    is_secret: h.is_secret,
                    default_value: h.default,
                    kind: McpConfigFieldKind::Header,
                })
                .collect();
            transports.push(McpTransportOption {
                label,
                transport,
                package_identifier: None,
                fields,
            });
        }

        // 2. Local stdio packages (npm, pypi, oci/docker)
        for pkg in srv.packages {
            let ident = pkg.identifier.trim().to_string();
            if ident.is_empty() {
                continue;
            }
            let t_kind = pkg
                .transport
                .as_ref()
                .map(|t| t.kind.to_ascii_lowercase())
                .unwrap_or_else(|| "stdio".to_string());
            if t_kind != "stdio" {
                continue;
            }
            let reg_lower = pkg.registry_type.to_ascii_lowercase();
            let (label, command, mut args) = match reg_lower.as_str() {
                "npm" => (
                    "npm (npx)".to_string(),
                    pkg.runtime_hint
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "npx".to_string()),
                    vec!["-y".to_string(), ident.clone()],
                ),
                "pypi" => (
                    "PyPI (uvx)".to_string(),
                    pkg.runtime_hint
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "uvx".to_string()),
                    vec![ident.clone()],
                ),
                "oci" | "docker" => (
                    "Docker (stdio)".to_string(),
                    "docker".to_string(),
                    vec![
                        "run".to_string(),
                        "-i".to_string(),
                        "--rm".to_string(),
                        ident.clone(),
                    ],
                ),
                _ => continue,
            };

            let mut fields = Vec::new();
            for env in pkg.environment_variables {
                if env.name.trim().is_empty() {
                    continue;
                }
                fields.push(McpConfigField {
                    name: env.name,
                    description: env.description.unwrap_or_default(),
                    is_required: env.is_required,
                    is_secret: env.is_secret,
                    default_value: env.default,
                    kind: McpConfigFieldKind::EnvVar,
                });
            }
            for arg in pkg.package_arguments {
                if let Some(fixed) = arg.value.filter(|v| !v.trim().is_empty()) {
                    args.push(fixed);
                } else if let Some(name) = arg.name.filter(|n| !n.trim().is_empty()) {
                    fields.push(McpConfigField {
                        name,
                        description: arg.description.unwrap_or_default(),
                        is_required: arg.is_required,
                        is_secret: arg.is_secret,
                        default_value: arg.default,
                        kind: McpConfigFieldKind::PackageArg,
                    });
                }
            }

            transports.push(McpTransportOption {
                label,
                transport: McpTransport::Stdio { command, args },
                package_identifier: Some(ident),
                fields,
            });
        }

        if transports.is_empty() {
            continue;
        }

        let server_key = derive_mcp_server_key(&srv.name);
        let title = srv
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| humanize_server_key(&server_key));
        let description = srv.description.unwrap_or_default().trim().to_string();
        let category = Some(infer_mcp_category(&srv.name, &title, &description));

        servers.push(McpMarketplaceEntry {
            id: srv.name,
            server_key,
            title,
            description,
            version: srv.version.unwrap_or_else(|| "latest".to_string()),
            category,
            is_featured: false,
            website_url: srv.website_url.filter(|u| !u.trim().is_empty()),
            repository_url: srv
                .repository
                .and_then(|r| r.url)
                .filter(|u| !u.trim().is_empty()),
            transports,
        });
    }

    Ok(McpRegistryPage {
        servers,
        next_cursor: parsed.metadata.and_then(|m| m.next_cursor),
    })
}

fn humanize_server_key(key: &str) -> String {
    key.split(['-', '_'])
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn curl_get_json(url: &str) -> Result<String> {
    let output = Command::new("curl")
        .args([
            "-fsSL",
            "--connect-timeout",
            HTTP_CONNECT_TIMEOUT_SECS,
            "--max-time",
            HTTP_MAX_TIME_SECS,
            "-H",
            "Accept: application/json",
            "-H",
            "User-Agent: term-emu-mcp-marketplace/1.0",
            url,
        ])
        .output()
        .with_context(|| format!("failed to invoke curl for {url}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("HTTP request failed for {url}: {}", stderr.trim());
    }
    String::from_utf8(output.stdout).context("MCP Registry response was not valid UTF-8")
}

pub fn default_mcp_registry_cache_path() -> Option<PathBuf> {
    dirs::cache_dir().map(|base| base.join("term-emu").join("mcp-registry-v1.json"))
}

pub fn load_cached_mcp_registry() -> Option<(McpRegistryPage, bool)> {
    let path = default_mcp_registry_cache_path()?;
    let meta = fs::metadata(&path).ok()?;
    let raw = fs::read_to_string(&path).ok()?;
    let page = parse_mcp_registry_json(&raw).ok()?;
    let is_fresh = meta
        .modified()
        .ok()
        .and_then(|m| SystemTime::now().duration_since(m).ok())
        .is_some_and(|age| age.as_secs() < REGISTRY_CACHE_TTL_SECS);
    Some((page, is_fresh))
}

fn save_cached_mcp_registry_raw(raw: &str) {
    let Some(path) = default_mcp_registry_cache_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, raw).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

/// Fetches a page of latest active MCP servers from the official MCP Registry.
pub fn fetch_mcp_registry_page(
    cursor: Option<&str>,
    limit: usize,
) -> Result<McpRegistryPage> {
    let clamped = limit.clamp(1, 100);
    let mut url = format!("{MCP_REGISTRY_API_BASE_URL}/servers?version=latest&limit={clamped}");
    if let Some(c) = cursor.filter(|s| !s.trim().is_empty()) {
        url.push_str("&cursor=");
        url.push_str(&url_encode_query(c));
    }
    let raw = curl_get_json(&url)?;
    let page = parse_mcp_registry_json(&raw)?;
    if cursor.is_none() && !page.servers.is_empty() {
        save_cached_mcp_registry_raw(&raw);
    }
    Ok(page)
}

/// Searches the official MCP Registry live for `query`.
pub fn search_mcp_registry(query: &str, limit: usize) -> Result<McpRegistryPage> {
    let trimmed = query.trim();
    if trimmed.chars().count() < 2 {
        return Ok(McpRegistryPage {
            servers: Vec::new(),
            next_cursor: None,
        });
    }
    let clamped = limit.clamp(1, 100);
    let encoded = url_encode_query(trimmed);
    let url = format!(
        "{MCP_REGISTRY_API_BASE_URL}/servers?version=latest&limit={clamped}&search={encoded}"
    );
    let raw = curl_get_json(&url)?;
    parse_mcp_registry_json(&raw)
}

// ============================================================================
// OMP `mcp.json` Discovery, Config Builder, Installation & Removal
// ============================================================================

pub fn omp_global_mcp_config_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".omp").join("agent").join("mcp.json"))
}

pub fn omp_project_mcp_config_path(project_cwd: &Path) -> PathBuf {
    project_cwd.join(".omp").join("mcp.json")
}

pub fn target_mcp_config_path(scope: OmpMcpScope, project_cwd: Option<&Path>) -> Result<PathBuf> {
    match scope {
        OmpMcpScope::Global => {
            omp_global_mcp_config_path().context("could not determine user home directory")
        }
        OmpMcpScope::Project => {
            let cwd = project_cwd.context("no active workspace directory for project install")?;
            if !cwd.is_dir() {
                bail!("workspace directory does not exist: {}", cwd.display());
            }
            Ok(omp_project_mcp_config_path(cwd))
        }
    }
}

/// Scans installed MCP servers across OMP global/project configs and companion configs.
pub fn scan_installed_omp_mcp_servers(project_cwd: Option<&Path>) -> Vec<InstalledMcpServer> {
    let mut candidates: Vec<(PathBuf, String, McpConfigScope, bool)> = Vec::new();
    if let Some(cwd) = project_cwd
        && cwd.is_dir()
    {
        candidates.push((
            omp_project_mcp_config_path(cwd),
            ".omp/mcp.json".to_string(),
            McpConfigScope::Project,
            true,
        ));
        candidates.push((
            cwd.join(".mcp.json"),
            ".mcp.json".to_string(),
            McpConfigScope::Project,
            true,
        ));
    }
    if let Some(path) = omp_global_mcp_config_path() {
        candidates.push((
            path,
            "~/.omp/agent/mcp.json".to_string(),
            McpConfigScope::User,
            true,
        ));
    }
    if let Some(home) = dirs::home_dir() {
        candidates.push((
            home.join(".claude.json"),
            "~/.claude.json".to_string(),
            McpConfigScope::User,
            false,
        ));
    }
    scan_installed_mcp_in_files(&candidates)
}

pub fn scan_installed_mcp_in_files(
    candidates: &[(PathBuf, String, McpConfigScope, bool)],
) -> Vec<InstalledMcpServer> {
    let mut out = Vec::new();
    for (path, source, scope, is_omp_managed) in candidates {
        let Ok(raw) = fs::read_to_string(path) else {
            continue;
        };
        let raw_root = serde_json::from_str::<Value>(&raw).ok();
        let servers_map = raw_root.as_ref().and_then(|v| {
            v.get("mcpServers")
                .or_else(|| v.get("mcp_servers"))
                .and_then(Value::as_object)
        });
        for entry in parse_mcp_config_json(&raw, source, *scope) {
            let mut env_keys = Vec::new();
            let mut header_keys = Vec::new();
            if let Some(obj) = servers_map
                .and_then(|m| m.get(&entry.name))
                .and_then(Value::as_object)
            {
                if let Some(env_obj) = obj.get("env").and_then(Value::as_object) {
                    env_keys = env_obj.keys().cloned().collect();
                    env_keys.sort();
                }
                if let Some(hdr_obj) = obj.get("headers").and_then(Value::as_object) {
                    header_keys = hdr_obj.keys().cloned().collect();
                    header_keys.sort();
                }
            }
            out.push(InstalledMcpServer {
                entry,
                config_path: path.clone(),
                is_omp_managed: *is_omp_managed,
                env_keys,
                header_keys,
            });
        }
    }
    out.sort_by(|a, b| {
        a.entry
            .scope
            .cmp(&b.entry.scope)
            .then_with(|| {
                a.entry
                    .name
                    .to_ascii_lowercase()
                    .cmp(&b.entry.name.to_ascii_lowercase())
            })
    });
    out
}

/// Builds the exact JSON value written under `mcpServers.<server_key>` in OMP's `mcp.json`.
pub fn build_omp_mcp_server_json(
    option: &McpTransportOption,
    field_values: &BTreeMap<String, String>,
) -> Value {
    let mut obj = Map::new();
    let mut env_map = Map::new();
    let mut headers_map = Map::new();
    let mut extra_args: Vec<String> = Vec::new();

    for field in &option.fields {
        let val = field_values
            .get(&field.name)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| field.default_value.clone());
        let Some(v) = val else {
            continue;
        };
        match field.kind {
            McpConfigFieldKind::EnvVar => {
                env_map.insert(field.name.clone(), Value::String(v));
            }
            McpConfigFieldKind::Header => {
                headers_map.insert(field.name.clone(), Value::String(v));
            }
            McpConfigFieldKind::PackageArg => {
                extra_args.push(v);
            }
        }
    }

    match &option.transport {
        McpTransport::Stdio { command, args } => {
            let mut full_args = args.clone();
            full_args.extend(extra_args);
            obj.insert("command".into(), Value::String(command.clone()));
            obj.insert(
                "args".into(),
                Value::Array(full_args.into_iter().map(Value::String).collect()),
            );
            if !env_map.is_empty() {
                obj.insert("env".into(), Value::Object(env_map));
            }
        }
        McpTransport::Http { url } => {
            obj.insert("type".into(), Value::String("http".into()));
            obj.insert("url".into(), Value::String(url.clone()));
            if !headers_map.is_empty() {
                obj.insert("headers".into(), Value::Object(headers_map));
            }
        }
        McpTransport::Sse { url } => {
            obj.insert("type".into(), Value::String("sse".into()));
            obj.insert("url".into(), Value::String(url.clone()));
            if !headers_map.is_empty() {
                obj.insert("headers".into(), Value::Object(headers_map));
            }
        }
    }

    Value::Object(obj)
}

/// Installs (or updates) an MCP server entry inside OMP's `mcp.json` atomically,
/// preserving all other configured MCP servers and unrelated keys.
pub fn install_mcp_server_to_omp(
    server_key: &str,
    option: &McpTransportOption,
    field_values: &BTreeMap<String, String>,
    scope: OmpMcpScope,
    project_cwd: Option<&Path>,
) -> Result<McpInstallOutcome> {
    let config_path = target_mcp_config_path(scope, project_cwd)?;
    install_mcp_server_to_file(server_key, option, field_values, &config_path, scope)
}

pub fn install_mcp_server_to_file(
    server_key: &str,
    option: &McpTransportOption,
    field_values: &BTreeMap<String, String>,
    config_path: &Path,
    scope: OmpMcpScope,
) -> Result<McpInstallOutcome> {
    let clean_key = server_key.trim();
    if clean_key.is_empty() {
        bail!("MCP server name cannot be empty");
    }

    let mut root_obj = read_or_init_mcp_json_root(config_path)?;
    let servers = root_obj
        .entry("mcpServers".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !servers.is_object() {
        *servers = Value::Object(Map::new());
    }
    let servers_map = servers.as_object_mut().expect("ensured object");
    servers_map.insert(
        clean_key.to_string(),
        build_omp_mcp_server_json(option, field_values),
    );

    write_mcp_json_atomic(config_path, &Value::Object(root_obj))?;
    Ok(McpInstallOutcome {
        server_key: clean_key.to_string(),
        config_path: config_path.to_path_buf(),
        scope,
    })
}

/// Removes an installed MCP server key from an OMP-managed `mcp.json` file.
pub fn uninstall_mcp_server_from_file(server_key: &str, config_path: &Path) -> Result<bool> {
    if !config_path.is_file() {
        return Ok(false);
    }
    let mut root_obj = read_or_init_mcp_json_root(config_path)?;
    let removed = root_obj
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .and_then(|map| map.remove(server_key))
        .is_some();
    if removed {
        write_mcp_json_atomic(config_path, &Value::Object(root_obj))?;
    }
    Ok(removed)
}

/// Renders a pretty preview snippet of the JSON block that will be written to `mcp.json`.
pub fn format_mcp_config_preview(
    server_key: &str,
    option: &McpTransportOption,
    field_values: &BTreeMap<String, String>,
) -> String {
    let entry_val = build_omp_mcp_server_json(option, field_values);
    let wrapped = json!({
        "mcpServers": {
            server_key: entry_val
        }
    });
    serde_json::to_string_pretty(&wrapped).unwrap_or_default()
}

fn read_or_init_mcp_json_root(path: &Path) -> Result<Map<String, Value>> {
    if !path.exists() {
        return Ok(Map::new());
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Map::new());
    }
    let parsed: Value = serde_json::from_str(&raw)
        .with_context(|| format!("invalid JSON in {}", path.display()))?;
    parsed
        .as_object()
        .cloned()
        .with_context(|| format!("expected top-level JSON object in {}", path.display()))
}

fn write_mcp_json_atomic(path: &Path, value: &Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create dir {}", parent.display()))?;
    }
    let pretty = serde_json::to_string_pretty(value)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, format!("{pretty}\n"))
        .with_context(|| format!("failed to write temp {}", tmp.display()))?;
    fs::rename(&tmp, path)
        .with_context(|| format!("failed to atomically replace {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_clean_mcp_server_keys() {
        assert_eq!(derive_mcp_server_key("app.linear/linear"), "linear");
        assert_eq!(
            derive_mcp_server_key("io.github.bytedance/mcp-server-filesystem"),
            "filesystem"
        );
        assert_eq!(
            derive_mcp_server_key("com.github/github-mcp-server"),
            "github"
        );
        assert_eq!(
            derive_mcp_server_key("ai.smithery/obsidian-github-mcp"),
            "obsidian-github"
        );
    }

    #[test]
    fn parses_registry_json_with_remotes_and_npm_packages() {
        let raw = r#"{
            "servers": [
                {
                    "server": {
                        "name": "app.linear/linear",
                        "title": "Linear",
                        "description": "Manage Linear issues",
                        "version": "1.0.0",
                        "websiteUrl": "https://linear.app",
                        "remotes": [
                            { "type": "streamable-http", "url": "https://mcp.linear.app/mcp" }
                        ]
                    }
                },
                {
                    "server": {
                        "name": "io.github.demo/mcp-server-demo",
                        "description": "Local demo stdio server",
                        "version": "0.2.0",
                        "packages": [
                            {
                                "registryType": "npm",
                                "identifier": "@demo/mcp",
                                "transport": { "type": "stdio" },
                                "environmentVariables": [
                                    { "name": "DEMO_API_KEY", "description": "API key", "isRequired": true, "isSecret": true }
                                ]
                            }
                        ]
                    }
                }
            ],
            "metadata": { "nextCursor": "next-123" }
        }"#;

        let page = parse_mcp_registry_json(raw).unwrap();
        assert_eq!(page.next_cursor.as_deref(), Some("next-123"));
        assert_eq!(page.servers.len(), 2);

        assert_eq!(page.servers[0].server_key, "linear");
        assert_eq!(page.servers[0].primary_transport_badge(), "http");

        assert_eq!(page.servers[1].server_key, "demo");
        assert_eq!(page.servers[1].primary_transport_badge(), "stdio");
        assert_eq!(page.servers[1].transports[0].fields.len(), 1);
        assert_eq!(page.servers[1].transports[0].fields[0].name, "DEMO_API_KEY");
    }

    #[test]
    fn installs_preserves_existing_scans_and_uninstalls_in_mcp_json() {
        let tmp = tempfile::tempdir().unwrap();
        let mcp_path = tmp.path().join("mcp.json");
        fs::write(
            &mcp_path,
            r#"{
  "mcpServers": {
    "existing": {
      "type": "http",
      "url": "https://example.com/mcp"
    }
  }
}"#,
        )
        .unwrap();

        let opt = McpTransportOption {
            label: "npm (npx)".into(),
            transport: McpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "firecrawl-mcp".into()],
            },
            package_identifier: Some("firecrawl-mcp".into()),
            fields: vec![McpConfigField {
                name: "FIRECRAWL_API_KEY".into(),
                description: "API key".into(),
                is_required: true,
                is_secret: true,
                default_value: None,
                kind: McpConfigFieldKind::EnvVar,
            }],
        };
        let mut vals = BTreeMap::new();
        vals.insert("FIRECRAWL_API_KEY".into(), "fc-secret-123".into());

        let outcome =
            install_mcp_server_to_file("firecrawl", &opt, &vals, &mcp_path, OmpMcpScope::Global)
                .unwrap();
        assert_eq!(outcome.server_key, "firecrawl");

        let scanned = scan_installed_mcp_in_files(&[(
            mcp_path.clone(),
            "~/.omp/agent/mcp.json".into(),
            McpConfigScope::User,
            true,
        )]);
        assert_eq!(scanned.len(), 2);
        let fc = scanned.iter().find(|s| s.entry.name == "firecrawl").unwrap();
        assert_eq!(fc.env_keys, vec!["FIRECRAWL_API_KEY"]);
        assert!(scanned.iter().any(|s| s.entry.name == "existing"));

        assert!(uninstall_mcp_server_from_file("firecrawl", &mcp_path).unwrap());
        let after = scan_installed_mcp_in_files(&[(
            mcp_path.clone(),
            "~/.omp/agent/mcp.json".into(),
            McpConfigScope::User,
            true,
        )]);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].entry.name, "existing");
    }

    #[test]
    fn featured_catalog_is_valid_and_unique() {
        let featured = featured_mcp_servers();
        assert!(featured.len() >= 15);
        let mut keys = HashSet::new();
        for item in &featured {
            assert!(keys.insert(item.server_key.clone()), "dup key {}", item.server_key);
            assert!(!item.transports.is_empty());
        }
    }
}
