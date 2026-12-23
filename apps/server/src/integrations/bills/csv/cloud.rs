//! The cost exports of the clouds that resell models: the AWS Cost and
//! Usage Report (legacy or Data Exports) for Bedrock, the Google Cloud
//! billing export (the cost table download or a `BigQuery` export saved as
//! CSV) for Google Cloud's Agent Platform, formerly Vertex AI, and the Azure Cost Management export for Foundry.
//! Also the Anthropic Console's own cost export, the file its Cost page
//! downloads, for the Claude API paid with API keys.
//! Each export's columns and words for charges live here and nowhere else.

use std::collections::BTreeMap;

use ::csv::StringRecord;
use serde::{Deserialize, Serialize};
use time::Date;
use tokencontroller_core::{Currency, Money};

use super::CsvBillError;
use super::sheet::{Column, Header, Sheet, cell, preamble_entry, read_amount, read_day};
use crate::integrations::bills::bill::{BillError, BillLine, BillOrigin, BillProvider, PulledBill};
use crate::integrations::bills::month::{BillMonth, Charging};
use crate::integrations::decimal::money_from_json_number;

/// Rows looked at for the header, after any preamble.
const HEADER_SEARCH_ROWS: usize = 50;

/// The scope of a bill whose export names no billing account.
const UNNAMED_ACCOUNT: &str = "default";

/// A cloud whose cost export can be uploaded as a bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cloud {
    /// Amazon Bedrock, from the AWS Cost and Usage Report.
    Bedrock,
    /// Google Cloud's Agent Platform, formerly Vertex AI, from the Google
    /// Cloud billing export.
    Vertex,
    /// Foundry and Azure `OpenAI`, from the Azure Cost Management export.
    Foundry,
    /// The Claude API paid with API keys, from the cost export the
    /// Anthropic Console's Cost page downloads. Chosen by the person who
    /// uploads it, never guessed from the file.
    AnthropicConsole,
}

impl Cloud {
    /// The bill's source API, as [`PulledBill::source_api`] gives it.
    #[must_use]
    pub const fn source_api(self) -> &'static str {
        match self {
            Self::Bedrock => "aws_cost_export",
            Self::Vertex => "gcp_billing_export",
            Self::Foundry => "azure_cost_export",
            Self::AnthropicConsole => "anthropic_console_export",
        }
    }

    const fn provider(self) -> BillProvider {
        match self {
            Self::Bedrock => BillProvider::AwsBedrock,
            Self::Vertex => BillProvider::GcpVertex,
            Self::Foundry => BillProvider::AzureFoundry,
            Self::AnthropicConsole => BillProvider::Anthropic,
        }
    }

    /// How the provider charges for what the export holds: the clouds as
    /// a marketplace, the Console by API key, as its Admin API pull does.
    const fn charging(self) -> Charging {
        match self {
            Self::Bedrock | Self::Vertex | Self::Foundry => Charging::CloudMarketplace,
            Self::AnthropicConsole => Charging::ApiKey,
        }
    }

    /// The currency of an export that names none: the Console's cost
    /// export gives its amounts in US dollars, in a column such as
    /// `cost_usd`.
    const fn default_currency(self) -> Option<Currency> {
        match self {
            Self::Bedrock | Self::Vertex | Self::Foundry => None,
            Self::AnthropicConsole => Some(Currency::USD),
        }
    }

    const fn service(self) -> &'static str {
        match self {
            Self::Bedrock => "Amazon Bedrock",
            Self::Vertex => "Agent Platform (Vertex AI)",
            Self::Foundry => "Foundry",
            Self::AnthropicConsole => "the Claude API",
        }
    }

    const fn export(self) -> &'static str {
        match self {
            Self::Bedrock => "an AWS Cost and Usage Report",
            Self::Vertex => "a Google Cloud billing export",
            Self::Foundry => "an Azure cost export",
            Self::AnthropicConsole => "an Anthropic Console cost export",
        }
    }

    /// The column names each role goes by in this cloud's exports, first
    /// match wins. Names are keys as [`super::sheet::column_key`] makes them.
    const fn names(self, role: Role) -> &'static [&'static str] {
        match (self, role) {
            (Self::Bedrock, Role::Date) => &["line_item_usage_start_date"],
            (Self::Bedrock, Role::Cost) => &["line_item_unblended_cost"],
            (Self::Bedrock, Role::Currency) => &["line_item_currency_code"],
            (Self::Bedrock, Role::Kind) => &["line_item_line_item_type"],
            (Self::Bedrock, Role::ProductCode) => &["line_item_product_code"],
            (Self::Bedrock, Role::ServiceCode) => &["product_servicecode"],
            (Self::Bedrock, Role::ProductName) => &["product_product_name"],
            (Self::Bedrock, Role::ItemDescription) => &["line_item_line_item_description"],
            (Self::Bedrock, Role::BillingEntity) => &["bill_billing_entity"],
            (Self::Bedrock, Role::Description) => {
                &["line_item_usage_type", "line_item_line_item_description"]
            }
            (Self::Bedrock, Role::Workspace) => &["line_item_usage_account_id"],
            (Self::Bedrock, Role::Scope) => &["bill_payer_account_id"],

            (Self::Vertex, Role::Date) => &["usage_start_date", "usage_start_time", "usage_date"],
            (Self::Vertex, Role::InvoiceMonth) => &["invoice_month"],
            (Self::Vertex, Role::Cost) => &["unrounded_cost", "cost"],
            (Self::Vertex | Self::AnthropicConsole, Role::Currency) => &["currency"],
            (Self::Vertex | Self::AnthropicConsole, Role::Kind) => &["cost_type"],
            (Self::Vertex, Role::CreditType) => &["credit_type"],
            (Self::Vertex, Role::Credits) => &["credits"],
            (Self::Vertex, Role::ServiceDescription) => &["service_description"],
            (Self::Vertex, Role::Seller) => &["seller_name"],
            (Self::Vertex, Role::Description) => &["sku_description", "service_description"],
            (Self::Vertex, Role::Workspace) => &["project_id"],
            (Self::Vertex, Role::Scope) => &["billing_account_id"],

            (Self::Foundry, Role::Date) => &["date", "usage_date", "charge_period_start"],
            (Self::Foundry, Role::Cost) => &[
                "cost_in_billing_currency",
                "pre_tax_cost",
                "billed_cost",
                "cost",
            ],
            (Self::Foundry, Role::Currency) => {
                &["billing_currency", "billing_currency_code", "currency"]
            }
            (Self::Foundry, Role::Kind) => &["charge_type", "charge_category"],
            (Self::Foundry, Role::MeterCategory) => &["meter_category", "x_sku_meter_category"],
            (Self::Foundry, Role::ServiceName) => &["service_name"],
            (Self::Foundry, Role::ConsumedService) => &["consumed_service"],
            (Self::Foundry, Role::Publisher) => &["publisher_name"],
            (Self::Foundry, Role::ProductName) => &["product_name"],
            (Self::Foundry, Role::Description) => {
                &["meter_name", "x_sku_meter_name", "product_name"]
            }
            (Self::Foundry, Role::Workspace) => &["resource_name", "resource_id", "instance_name"],
            (Self::Foundry, Role::Scope) => &["billing_account_id", "subscription_id"],

            // The Console's cost export: usage_date_utc, model, workspace,
            // api_key, usage_type, context_window, token_type, cost_usd,
            // list_price_usd, cost_type and more. cost_usd is what was
            // billed; list_price_usd is never read. Some downloads split
            // the cost into billed_usd_token and billed_usd_web_search.
            (Self::AnthropicConsole, Role::Date) => &["usage_date_utc", "usage_date", "date"],
            (Self::AnthropicConsole, Role::Cost) => &[
                "cost_usd",
                "billed_usd_token",
                "billed_usd",
                "cost",
                "amount",
            ],
            (Self::AnthropicConsole, Role::ExtraCost) => &["billed_usd_web_search"],
            (Self::AnthropicConsole, Role::Description) => {
                &["model", "model_version", "description"]
            }
            (Self::AnthropicConsole, Role::Detail) => &["token_type"],
            (Self::AnthropicConsole, Role::Workspace) => &["workspace", "workspace_id"],
            (Self::AnthropicConsole, Role::Scope) => &["organization_id"],

            _ => &[],
        }
    }

    /// Roles the header must have.
    const fn required(self) -> &'static [Role] {
        match self {
            Self::Bedrock | Self::Foundry | Self::AnthropicConsole => &[Role::Date, Role::Cost],
            Self::Vertex => &[Role::Cost, Role::ServiceDescription],
        }
    }

    /// Roles of which the header must have at least one.
    const fn one_of(self) -> &'static [Role] {
        match self {
            Self::Bedrock => &[Role::ProductCode, Role::ServiceCode, Role::ProductName],
            Self::Vertex => &[Role::Date, Role::InvoiceMonth],
            Self::Foundry => &[
                Role::MeterCategory,
                Role::ServiceName,
                Role::ConsumedService,
                Role::Publisher,
                Role::ProductName,
            ],
            Self::AnthropicConsole => &[Role::Description],
        }
    }
}

/// What a column means, whatever the cloud calls it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Role {
    Date,
    InvoiceMonth,
    Cost,
    Currency,
    /// Usage, credit, discount, tax: the line item, cost or charge type.
    Kind,
    CreditType,
    Credits,
    ProductCode,
    ServiceCode,
    ProductName,
    ItemDescription,
    BillingEntity,
    ServiceDescription,
    Seller,
    MeterCategory,
    ServiceName,
    ConsumedService,
    Publisher,
    Description,
    /// A second word for a line beside its description, such as the
    /// Console's token type.
    Detail,
    /// A second cost column on the same row, such as the Console's web
    /// search cost beside its token cost.
    ExtraCost,
    Workspace,
    Scope,
}

const ROLES: [Role; 23] = [
    Role::Date,
    Role::InvoiceMonth,
    Role::Cost,
    Role::Currency,
    Role::Kind,
    Role::CreditType,
    Role::Credits,
    Role::ProductCode,
    Role::ServiceCode,
    Role::ProductName,
    Role::ItemDescription,
    Role::BillingEntity,
    Role::ServiceDescription,
    Role::Seller,
    Role::MeterCategory,
    Role::ServiceName,
    Role::ConsumedService,
    Role::Publisher,
    Role::Description,
    Role::Detail,
    Role::ExtraCost,
    Role::Workspace,
    Role::Scope,
];

/// What a row adds to the bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Charge {
    Usage,
    Discount,
    Credit,
    /// Tax, flat fees, totals: not metered usage.
    Skip,
}

/// The columns of one export, by role.
struct Columns {
    cloud: Cloud,
    found: BTreeMap<Role, Column>,
}

impl Columns {
    /// The header's columns, or `None` if it lacks one the cloud needs.
    fn find(cloud: Cloud, header: &Header) -> Option<Self> {
        let found: BTreeMap<Role, Column> = ROLES
            .iter()
            .filter_map(|role| Some((*role, header.find(cloud.names(*role))?)))
            .collect();
        let has_required = cloud.required().iter().all(|role| found.contains_key(role));
        let has_one = cloud.one_of().iter().any(|role| found.contains_key(role));
        (has_required && has_one).then_some(Self { cloud, found })
    }

    fn get(&self, role: Role) -> Option<&Column> {
        self.found.get(&role)
    }

    fn value<'r>(&self, record: &'r StringRecord, role: Role) -> &'r str {
        cell(record, self.get(role))
    }

    fn lower(&self, record: &StringRecord, role: Role) -> String {
        self.value(record, role).to_lowercase()
    }
}

/// What the rows counted so far add up to.
struct Totals {
    currency: Option<Currency>,
    scope: Option<String>,
    usage: BTreeMap<(Date, Option<String>, String), Money>,
    /// The usage rows that are provisioned throughput: a fixed fee for
    /// capacity, not metered by token.
    provisioned: Vec<Money>,
    discounts: Vec<Money>,
    credits: Vec<Money>,
}

/// Finds the header, which may follow a few lines of preamble, then adds up
/// the AI service's rows in the month.
pub(super) fn parse(
    cloud: Cloud,
    text: &str,
    period: BillMonth,
) -> Result<PulledBill, CsvBillError> {
    let mut sheet = Sheet::new(text);
    let decimal_comma = sheet.decimal_comma();
    let mut preamble = BTreeMap::new();
    let mut found = None;
    let mut token_counts_only = false;
    for row in sheet.by_ref().take(HEADER_SEARCH_ROWS) {
        let (_, record) = row?;
        let header = Header::new(&record);
        if let Some(columns) = Columns::find(cloud, &header) {
            found = Some((columns, header.currency));
            break;
        }
        token_counts_only |= header.find(&["usage_output_tokens"]).is_some();
        preamble_entry(&record, &mut preamble);
    }
    let Some((columns, header_currency)) = found else {
        if cloud == Cloud::AnthropicConsole && token_counts_only {
            return Err(CsvBillError::file(
                "This is the Anthropic Console's usage export: it counts tokens but holds no \
                 money. Export the Cost page of the Console instead and upload that file.",
            ));
        }
        return Err(not_an_export(cloud));
    };
    let fallback_currency = header_currency
        .or_else(|| {
            preamble
                .get("currency")
                .and_then(|code| Currency::new(&code.trim().to_ascii_uppercase()).ok())
        })
        .or_else(|| cloud.default_currency());

    let mut totals = Totals {
        currency: None,
        scope: None,
        usage: BTreeMap::new(),
        provisioned: Vec::new(),
        discounts: Vec::new(),
        credits: Vec::new(),
    };
    for row in sheet {
        let (number, record) = row?;
        let read = Row {
            columns: &columns,
            number,
            record: &record,
            decimal_comma,
        };
        read.add_to(&mut totals, period, fallback_currency)?;
    }

    let Some(currency) = totals.currency else {
        return Err(CsvBillError::file(format!(
            "No row of this export is {} cost in {period}. Check that the export covers \
             {period} and includes {}.",
            cloud.service(),
            cloud.service()
        )));
    };
    let too_large = |_| CsvBillError::file("The amounts in this export are too large to add up.");
    let discount = Money::sum(totals.discounts, currency)
        .and_then(Money::checked_neg)
        .map_err(too_large)?;
    let credit = Money::sum(totals.credits, currency)
        .and_then(Money::checked_neg)
        .map_err(too_large)?;
    let provisioned = Money::sum(totals.provisioned, currency).map_err(too_large)?;
    let lines = totals
        .usage
        .into_iter()
        .map(|((date, workspace, description), amount)| BillLine {
            date,
            workspace,
            api_key_id: None,
            model: None,
            description,
            amount,
        })
        .collect();
    let scope = totals
        .scope
        .or_else(|| preamble.get("billing_account_id").cloned())
        .unwrap_or_else(|| UNNAMED_ACCOUNT.to_owned());
    let origin = BillOrigin {
        provider: cloud.provider(),
        cost_source: cloud.charging(),
        source_api: cloud.source_api(),
        scope,
    };
    PulledBill::from_lines(origin, period, lines, discount, credit, true)
        .map(|bill| bill.with_fixed_fee(provisioned))
        .map_err(|error| {
            CsvBillError::file(match error {
                BillError::Money(_) => {
                    "The amounts in this export are too large to add up.".to_owned()
                }
                other => format!("The export does not add up: {other}."),
            })
        })
}

fn not_an_export(cloud: Cloud) -> CsvBillError {
    let mut names: Vec<&str> = cloud
        .required()
        .iter()
        .filter_map(|role| cloud.names(*role).first().copied())
        .collect();
    let one_of: Vec<&str> = cloud
        .one_of()
        .iter()
        .filter_map(|role| cloud.names(*role).first().copied())
        .collect();
    names.push("and one of");
    let wanted = format!("{} {}", names.join(", "), one_of.join(", "));
    CsvBillError::file(format!(
        "This is not {} for {}: no row names the columns it needs ({wanted}).",
        cloud.export(),
        cloud.service()
    ))
}

/// One data row of an export.
struct Row<'a> {
    columns: &'a Columns,
    number: u64,
    record: &'a StringRecord,
    decimal_comma: bool,
}

impl Row<'_> {
    fn problem(&self, role: Role, message: String) -> CsvBillError {
        CsvBillError::at(self.number, self.columns.get(role), message)
    }

    fn add_to(
        &self,
        totals: &mut Totals,
        period: BillMonth,
        fallback_currency: Option<Currency>,
    ) -> Result<(), CsvBillError> {
        if self.is_total() || !self.is_ai_service() || !self.in_period(period)? {
            return Ok(());
        }
        let charge = self.charge()?;
        if charge == Charge::Skip {
            return Ok(());
        }
        let currency = self.currency(totals.currency, fallback_currency)?;
        totals.currency = Some(currency);
        if totals.scope.is_none() {
            let scope = self.columns.value(self.record, Role::Scope);
            totals.scope = (!scope.is_empty()).then(|| scope.to_owned());
        }

        let cost_text = self.columns.value(self.record, Role::Cost);
        let cost = if cost_text.is_empty() {
            Money::zero(currency)
        } else {
            read_amount(cost_text, currency, self.decimal_comma).map_err(|_| {
                self.problem(
                    Role::Cost,
                    format!("{cost_text:?} is not an amount. Write a plain number such as 12.34."),
                )
            })?
        };
        match charge {
            Charge::Usage => {
                if self.is_provisioned() {
                    totals.provisioned.push(cost);
                }
                let key = self.line_key(period)?;
                self.add_usage(totals, key, cost)?;
                self.add_extra_cost(totals, period, currency)?;
            }
            Charge::Discount => totals.discounts.push(cost),
            Charge::Credit => totals.credits.push(cost),
            Charge::Skip => {}
        }
        self.add_credits(totals, currency)
    }

    fn add_usage(
        &self,
        totals: &mut Totals,
        key: (Date, Option<String>, String),
        cost: Money,
    ) -> Result<(), CsvBillError> {
        let sum = match totals.usage.get(&key) {
            Some(earlier) => earlier.checked_add(cost).map_err(|_| self.too_large())?,
            None => cost,
        };
        totals.usage.insert(key, sum);
        Ok(())
    }

    /// A second cost on the same row, such as the Console's web search
    /// cost beside its token cost: a line of its own, left out at zero.
    fn add_extra_cost(
        &self,
        totals: &mut Totals,
        period: BillMonth,
        currency: Currency,
    ) -> Result<(), CsvBillError> {
        let text = self.columns.value(self.record, Role::ExtraCost);
        if text.is_empty() {
            return Ok(());
        }
        let cost = read_amount(text, currency, self.decimal_comma).map_err(|_| {
            self.problem(
                Role::ExtraCost,
                format!("{text:?} is not an amount. Write a plain number such as 12.34."),
            )
        })?;
        if cost.is_zero() {
            return Ok(());
        }
        let (day, workspace, _) = self.line_key(period)?;
        self.add_usage(totals, (day, workspace, "Web search".to_owned()), cost)
    }

    /// Whether the row is a total under the others, as some downloads of
    /// the Console's export end: its date cell says so.
    fn is_total(&self) -> bool {
        self.columns.cloud == Cloud::AnthropicConsole
            && self
                .columns
                .lower(self.record, Role::Date)
                .contains("total")
    }

    fn too_large(&self) -> CsvBillError {
        CsvBillError::at(self.number, None, "The amounts are too large to add up.")
    }

    /// Whether the row is the cloud's AI service.
    fn is_ai_service(&self) -> bool {
        let lower = |role| self.columns.lower(self.record, role);
        match self.columns.cloud {
            Cloud::Bedrock => {
                let bedrock_codes = ["amazonbedrock", "amazonbedrockservice"];
                let coded = [Role::ProductCode, Role::ServiceCode]
                    .into_iter()
                    .any(|role| bedrock_codes.contains(&lower(role).as_str()));
                let names = [Role::ProductName, Role::ItemDescription].map(lower);
                // Claude billed through AWS Marketplace has its own product
                // code; its product name or description says what it is.
                let marketplace = lower(Role::BillingEntity).contains("marketplace")
                    && [Role::ProductName, Role::ItemDescription, Role::Description]
                        .map(lower)
                        .iter()
                        .any(|text| text.contains("claude") || text.contains("anthropic"));
                coded || names.iter().any(|name| name.contains("bedrock")) || marketplace
            }
            Cloud::Vertex => {
                let service = lower(Role::ServiceDescription);
                service == "vertex ai"
                    || service.contains("agent platform")
                    || service.contains("claude")
                    || service.contains("anthropic")
                    || lower(Role::Seller).contains("anthropic")
            }
            Cloud::Foundry => {
                let categories = [Role::MeterCategory, Role::ServiceName].map(lower);
                let ai_category = categories.iter().any(|category| {
                    ["foundry", "openai", "cognitive services", "ai services"]
                        .iter()
                        .any(|word| category.contains(word))
                });
                let product = lower(Role::ProductName);
                ai_category
                    || lower(Role::ConsumedService) == "microsoft.cognitiveservices"
                    || lower(Role::Publisher).contains("anthropic")
                    || ["claude", "openai", "foundry"]
                        .iter()
                        .any(|word| product.contains(word))
            }
            // Everything in the Console's export is the Claude API.
            Cloud::AnthropicConsole => true,
        }
    }

    /// Whether the row is provisioned throughput, which each cloud names in
    /// its usage type, SKU or meter: Bedrock Provisioned Throughput, Vertex
    /// AI Provisioned Throughput, Azure `OpenAI` Provisioned Managed
    /// deployments.
    fn is_provisioned(&self) -> bool {
        [Role::Description, Role::ItemDescription, Role::ProductName]
            .into_iter()
            .any(|role| {
                let text: String = self
                    .columns
                    .value(self.record, role)
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .map(|c| c.to_ascii_lowercase())
                    .collect();
                text.contains("provisioned")
            })
    }

    /// Whether the row belongs to the month: by its invoice month where the
    /// export has one, otherwise by the day its usage started.
    fn in_period(&self, period: BillMonth) -> Result<bool, CsvBillError> {
        let month = self.columns.value(self.record, Role::InvoiceMonth);
        if !month.is_empty() {
            let spelled = match (month.get(..4), month.get(4..)) {
                (Some(year), Some(number)) if month.len() == 6 => format!("{year}-{number}"),
                _ => month.to_owned(),
            };
            let invoice = BillMonth::parse(&spelled).map_err(|_| {
                self.problem(
                    Role::InvoiceMonth,
                    format!("{month:?} is not an invoice month such as 202609."),
                )
            })?;
            return Ok(invoice == period);
        }
        let text = self.columns.value(self.record, Role::Date);
        let day = read_day(text).ok_or_else(|| {
            self.problem(
                Role::Date,
                format!("{text:?} is not a date. Exports write dates such as 2026-09-01."),
            )
        })?;
        Ok(period.contains(day.midnight().assume_utc()))
    }

    fn charge(&self) -> Result<Charge, CsvBillError> {
        let text = self.columns.value(self.record, Role::Kind);
        let key: String = text
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        let credit_type = self.columns.value(self.record, Role::CreditType);
        let charge = match self.columns.cloud {
            Cloud::Bedrock => match key.as_str() {
                "" | "usage" | "discountedusage" | "savingsplancoveredusage" => Some(Charge::Usage),
                "credit" | "refund" => Some(Charge::Credit),
                "savingsplannegation" => Some(Charge::Discount),
                discount if discount.ends_with("discount") => Some(Charge::Discount),
                "tax" | "fee" | "rifee" | "savingsplanrecurringfee" | "savingsplanupfrontfee" => {
                    Some(Charge::Skip)
                }
                _ => None,
            },
            Cloud::Vertex if !credit_type.is_empty() => Some(credit_charge(credit_type)),
            Cloud::Vertex => match key.as_str() {
                "" | "usage" | "regular" => Some(Charge::Usage),
                "adjustment" => Some(Charge::Credit),
                "tax" | "total" | "roundingerror" => Some(Charge::Skip),
                _ => None,
            },
            Cloud::Foundry => match key.as_str() {
                "" | "usage" => Some(Charge::Usage),
                "refund" | "credit" | "adjustment" => Some(Charge::Credit),
                "tax" | "purchase" | "unusedreservation" | "unusedsavingsplan"
                | "roundingadjustment" => Some(Charge::Skip),
                _ => None,
            },
            // The Console names kinds of usage (tokens, web search, code
            // execution, and new ones as Anthropic adds them): all usage,
            // so a new kind is counted, not refused.
            Cloud::AnthropicConsole => match key.as_str() {
                "credit" | "refund" | "promotion" | "adjustment" => Some(Charge::Credit),
                "tax" | "total" | "subtotal" => Some(Charge::Skip),
                discount if discount.ends_with("discount") => Some(Charge::Discount),
                _ => Some(Charge::Usage),
            },
        };
        charge.ok_or_else(|| {
            self.problem(
                Role::Kind,
                format!(
                    "{text:?} is a kind of charge Token Controller does not know, so it cannot \
                     tell whether it is usage, a discount or a credit."
                ),
            )
        })
    }

    fn currency(
        &self,
        so_far: Option<Currency>,
        fallback: Option<Currency>,
    ) -> Result<Currency, CsvBillError> {
        let code = self.columns.value(self.record, Role::Currency);
        let currency = if code.is_empty() {
            fallback.ok_or_else(|| {
                CsvBillError::at(
                    self.number,
                    None,
                    "The export does not say its currency. Include the currency column.",
                )
            })?
        } else {
            Currency::new(&code.to_ascii_uppercase()).map_err(|_| {
                self.problem(
                    Role::Currency,
                    format!("{code:?} is not a currency. Exports use codes such as USD."),
                )
            })?
        };
        match so_far {
            Some(earlier) if earlier != currency => Err(self.problem(
                Role::Currency,
                format!(
                    "This row is in {currency}, but the rows before are in {earlier}. A bill \
                     has one currency, so export one billing account at a time."
                ),
            )),
            _ => Ok(currency),
        }
    }

    /// The line a usage row adds to: its day, account or project, and kind
    /// of usage. A row counted by its invoice month whose usage started in
    /// another month goes on the month's first day.
    fn line_key(&self, period: BillMonth) -> Result<(Date, Option<String>, String), CsvBillError> {
        let day = read_day(self.columns.value(self.record, Role::Date))
            .filter(|day| period.contains(day.midnight().assume_utc()));
        let day = match day {
            Some(day) => day,
            None => Date::from_calendar_date(period.year(), period.month(), 1)
                .map_err(|_| self.too_large())?,
        };
        let workspace = self.columns.value(self.record, Role::Workspace);
        let description = self.columns.value(self.record, Role::Description);
        let detail = self.columns.value(self.record, Role::Detail);
        let description = match (description.is_empty(), detail.is_empty()) {
            (true, _) => self.columns.cloud.service().to_owned(),
            (false, true) => description.to_owned(),
            (false, false) => format!("{description}, {detail}"),
        };
        Ok((
            day,
            (!workspace.is_empty()).then(|| workspace.to_owned()),
            description,
        ))
    }

    /// The credits a `BigQuery` export carries on a usage row: one number,
    /// or the JSON list of credits with their amounts and types.
    fn add_credits(&self, totals: &mut Totals, currency: Currency) -> Result<(), CsvBillError> {
        let text = self.columns.value(self.record, Role::Credits);
        if text.is_empty() {
            return Ok(());
        }
        let unreadable = || {
            self.problem(
                Role::Credits,
                format!("{text:?} is not a credit amount or a list of credits with amounts."),
            )
        };
        if text.starts_with('[') {
            let credits: Vec<ExportedCredit> =
                serde_json::from_str(text).map_err(|_| unreadable())?;
            for credit in credits {
                let amount =
                    money_from_json_number(&credit.amount, currency).map_err(|_| unreadable())?;
                match credit_charge(credit.kind.as_deref().unwrap_or_default()) {
                    Charge::Discount => totals.discounts.push(amount),
                    _ => totals.credits.push(amount),
                }
            }
        } else {
            let amount =
                read_amount(text, currency, self.decimal_comma).map_err(|_| unreadable())?;
            totals.credits.push(amount);
        }
        Ok(())
    }
}

/// One credit in a `BigQuery` export's `credits` list.
#[derive(Deserialize)]
struct ExportedCredit {
    amount: serde_json::Number,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

/// Whether a Google Cloud credit type is a discount, such as a committed use
/// discount or reseller margin, or a credit, such as a promotion or the free
/// tier.
fn credit_charge(credit_type: &str) -> Charge {
    let key: String = credit_type
        .trim()
        .chars()
        .map(|c| match c {
            ' ' | '-' => '_',
            other => other.to_ascii_uppercase(),
        })
        .collect();
    let discount = key.contains("DISCOUNT")
        || matches!(
            key.as_str(),
            "RESELLER_MARGIN" | "SUBSCRIPTION_BENEFIT" | "FEE_UTILIZATION_OFFSET"
        );
    if discount {
        Charge::Discount
    } else {
        Charge::Credit
    }
}

// Recorded exports follow each cloud's documented columns:
// AWS: https://docs.aws.amazon.com/cur/latest/userguide/table-dictionary-cur2.html
//   (Data Exports, CUR 2.0) and the legacy CUR's `lineItem/...` names;
// Google Cloud: https://cloud.google.com/billing/docs/how-to/cost-table (cost
//   table download) and https://cloud.google.com/billing/docs/how-to/export-data-bigquery-tables/standard-usage
//   (BigQuery export);
// Azure: https://learn.microsoft.com/azure/cost-management-billing/automate/understand-usage-details-fields
#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    const BEDROCK: &str = include_str!("../../../../tests/fixtures/bills/bedrock_cur2.csv");
    const BEDROCK_LEGACY: &str =
        include_str!("../../../../tests/fixtures/bills/bedrock_legacy_cur.csv");
    const VERTEX_COST_TABLE: &str =
        include_str!("../../../../tests/fixtures/bills/vertex_cost_table.csv");
    const VERTEX_BIGQUERY: &str =
        include_str!("../../../../tests/fixtures/bills/vertex_bigquery_export.csv");
    const FOUNDRY: &str = include_str!("../../../../tests/fixtures/bills/foundry_cost_details.csv");
    const BEDROCK_PROVISIONED: &str =
        include_str!("../../../../tests/fixtures/bills/bedrock_cur2_provisioned.csv");
    const VERTEX_PROVISIONED: &str =
        include_str!("../../../../tests/fixtures/bills/vertex_bigquery_provisioned.csv");
    const FOUNDRY_PROVISIONED: &str =
        include_str!("../../../../tests/fixtures/bills/foundry_cost_provisioned.csv");
    const CONSOLE: &str =
        include_str!("../../../../tests/fixtures/bills/anthropic_console_cost.csv");

    fn september() -> BillMonth {
        BillMonth::parse("2026-09").unwrap()
    }

    fn error(cloud: Cloud, text: &str) -> String {
        parse(cloud, text, september()).unwrap_err().to_string()
    }

    #[test]
    fn bedrock_counts_its_own_rows_in_the_period() {
        let bill = parse(Cloud::Bedrock, BEDROCK, september()).unwrap();
        assert_eq!(bill.provider(), BillProvider::AwsBedrock);
        assert_eq!(bill.cost_source(), Charging::CloudMarketplace);
        assert_eq!(bill.source_id(), "aws_cost_export:999988887777:2026-09");
        assert_eq!(bill.currency(), Currency::USD);
        assert_eq!(bill.gross().nanos(), 54_500_000_000);
        assert_eq!(bill.discount().nanos(), 4_675_000_000);
        assert_eq!(bill.credit().nanos(), 10_000_000_000);
        assert_eq!(bill.net().nanos(), 39_825_000_000);
        assert!(bill.is_final());

        let lines = bill.lines();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].date, date!(2026 - 09 - 01));
        assert_eq!(lines[0].workspace.as_deref(), Some("111122223333"));
        assert_eq!(lines[0].description, "USE1-Claude4.6Sonnet-input-tokens");
        // Two hours of the same usage on the same day are one line.
        assert_eq!(lines[0].amount.nanos(), 14_000_000_000);
        assert_eq!(lines[2].workspace.as_deref(), Some("444455556666"));
        // Claude billed through AWS Marketplace counts too.
        assert_eq!(lines[3].date, date!(2026 - 09 - 03));
        assert_eq!(lines[3].amount.nanos(), 7_750_000_000);
    }

    #[test]
    fn the_legacy_cost_and_usage_report_is_read_too() {
        let bill = parse(Cloud::Bedrock, BEDROCK_LEGACY, september()).unwrap();
        assert_eq!(bill.currency(), Currency::EUR);
        assert_eq!(bill.gross().nanos(), 2_800_000_000);
        assert_eq!(bill.net(), bill.gross());
        assert_eq!(bill.lines().len(), 1);
        assert_eq!(bill.source_id(), "aws_cost_export:999988887777:2026-09");
    }

    #[test]
    fn vertex_reads_the_cost_table_with_its_preamble() {
        let bill = parse(Cloud::Vertex, VERTEX_COST_TABLE, september()).unwrap();
        assert_eq!(bill.provider(), BillProvider::GcpVertex);
        assert_eq!(
            bill.source_id(),
            "gcp_billing_export:01A2B3-C4D5E6-F7A8B9:2026-09"
        );
        // The currency comes from the lines above the header.
        assert_eq!(bill.currency(), Currency::EUR);
        assert_eq!(bill.gross().nanos(), 76_000_000_000);
        assert_eq!(bill.discount().nanos(), 1_500_000_000);
        assert_eq!(bill.credit().nanos(), 5_000_000_000);
        assert_eq!(bill.net().nanos(), 69_500_000_000);
        let lines = bill.lines();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].workspace.as_deref(), Some("storefront-prod"));
        assert_eq!(lines[0].description, "Claude Sonnet 4.5 Output Tokens");
        assert_eq!(lines[2].date, date!(2026 - 09 - 02));
    }

    #[test]
    fn vertex_reads_a_bigquery_export_by_invoice_month() {
        let bill = parse(Cloud::Vertex, VERTEX_BIGQUERY, september()).unwrap();
        assert_eq!(bill.currency(), Currency::USD);
        assert_eq!(bill.gross().nanos(), 10_000_000_000);
        assert_eq!(bill.discount().nanos(), 850_000_000);
        assert_eq!(bill.credit().nanos(), 2_000_000_000);
        assert_eq!(bill.net().nanos(), 7_150_000_000);
        let lines = bill.lines();
        assert_eq!(lines.len(), 2);
        // Usage that started in October UTC but is on the September invoice.
        assert_eq!(lines[0].date, date!(2026 - 09 - 01));
        assert_eq!(lines[0].amount.nanos(), 1_500_000_000);
        assert_eq!(lines[1].date, date!(2026 - 09 - 30));
    }

    #[test]
    fn the_last_hour_of_october_stays_in_october() {
        let header = "service.description,usage_start_time,usage_end_time,cost,currency";
        let row = "Vertex AI,2026-10-31 23:00:00 UTC,2026-11-01 00:00:00 UTC,3.04,USD";
        let inside = "Vertex AI,2026-11-02 10:00:00 UTC,2026-11-02 11:00:00 UTC,1.00,USD";
        let november = BillMonth::parse("2026-11").unwrap();
        let by_start = format!("{header}\n{row}\n{inside}\n");
        let bill = parse(Cloud::Vertex, &by_start, november).unwrap();
        assert_eq!(bill.gross().nanos(), 1_000_000_000);
        let on_invoice = |month: &str| {
            let text = format!("{header},invoice.month\n{row},{month}\n{inside},202611\n");
            parse(Cloud::Vertex, &text, november)
                .unwrap()
                .gross()
                .nanos()
        };
        assert_eq!(on_invoice("202610"), 1_000_000_000);
        assert_eq!(on_invoice("202611"), 4_040_000_000);
    }

    #[test]
    fn the_new_name_agent_platform_is_read_too() {
        let text = "service.description,usage_start_time,cost,currency\n\
                    Agent Platform,2026-09-05 10:00:00 UTC,2.00,USD\n";
        let bill = parse(Cloud::Vertex, text, september()).unwrap();
        assert_eq!(bill.gross().nanos(), 2_000_000_000);
    }

    #[test]
    fn vertex_credits_may_be_one_number() {
        let text = "service.description,usage_start_time,cost,currency,credits\n\
                    Vertex AI,2026-09-05 10:00:00 UTC,4.00,USD,-0.25\n\
                    Vertex AI,2026-09-05 11:00:00 UTC,1.00,USD,\n";
        let bill = parse(Cloud::Vertex, text, september()).unwrap();
        assert_eq!(bill.gross().nanos(), 5_000_000_000);
        assert_eq!(bill.credit().nanos(), 250_000_000);
        assert_eq!(bill.source_id(), "gcp_billing_export:default:2026-09");
        assert_eq!(bill.lines().len(), 1);
        assert_eq!(bill.lines()[0].description, "Vertex AI");
    }

    #[test]
    fn foundry_counts_models_cognitive_services_and_claude() {
        let bill = parse(Cloud::Foundry, FOUNDRY, september()).unwrap();
        assert_eq!(bill.provider(), BillProvider::AzureFoundry);
        assert_eq!(
            bill.source_id(),
            "azure_cost_export:8b2d7c3e-1f4a-4e6b-9c0d-2a5f8e1b3c7d:\
             5e9a1c2b-3d4f-4a6b-8c7d-9e0f1a2b3c4d_2019-05-31:2026-09"
        );
        assert_eq!(bill.currency(), Currency::EUR);
        assert_eq!(bill.gross().nanos(), 59_800_000_000);
        assert!(bill.discount().is_zero());
        assert_eq!(bill.credit().nanos(), 5_000_000_000);
        assert_eq!(bill.net().nanos(), 54_800_000_000);
        let lines = bill.lines();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].description, "gpt-5 Inp glbl Tokens");
        assert!(
            lines[0]
                .workspace
                .as_deref()
                .is_some_and(|resource| resource.ends_with("/accounts/acme-openai"))
        );
        assert_eq!(lines[3].description, "Claude Consumption Units");
        assert_eq!(lines[3].date, date!(2026 - 09 - 03));
    }

    #[test]
    fn a_semicolon_export_with_a_bom_and_decimal_commas_is_read() {
        let text = "\u{feff}Date;MeterCategory;MeterName;CostInBillingCurrency;BillingCurrencyCode\n\
                    09/01/2026;Foundry Models;gpt-5 Inp glbl Tokens;1,50;EUR\n\
                    \"09/02/2026\";\"Azure OpenAI\";\"gpt-5; batch\";\"2,25\";EUR\n";
        let bill = parse(Cloud::Foundry, text, september()).unwrap();
        assert_eq!(bill.gross().nanos(), 3_750_000_000);
        assert_eq!(bill.lines()[1].description, "gpt-5; batch");
    }

    #[test]
    fn a_file_that_is_not_the_export_says_so() {
        assert_eq!(
            error(
                Cloud::Bedrock,
                "period,cost_source,gross,discount,credit,net,currency\n"
            ),
            "This is not an AWS Cost and Usage Report for Amazon Bedrock: no row names the \
             columns it needs (line_item_usage_start_date, line_item_unblended_cost, and \
             one of line_item_product_code, product_servicecode, product_product_name)."
        );
        assert_eq!(
            error(Cloud::Vertex, BEDROCK),
            "This is not a Google Cloud billing export for Agent Platform (Vertex AI): no row names the \
             columns it needs (unrounded_cost, service_description, and one of \
             usage_start_date, invoice_month)."
        );
        assert!(error(Cloud::Foundry, "").starts_with("This is not an Azure cost export"));
    }

    #[test]
    fn no_rows_in_the_period_is_an_error() {
        let november = BillMonth::parse("2026-11").unwrap();
        assert_eq!(
            parse(Cloud::Bedrock, BEDROCK, november)
                .unwrap_err()
                .to_string(),
            "No row of this export is Amazon Bedrock cost in 2026-11. Check that the export \
             covers 2026-11 and includes Amazon Bedrock."
        );
    }

    #[test]
    fn rows_that_cannot_be_read_name_their_row_and_column() {
        let header = "line_item_usage_start_date,line_item_product_code,line_item_line_item_type,\
                      line_item_unblended_cost,line_item_currency_code\n";
        let row = |values: &str| error(Cloud::Bedrock, &format!("{header}{values}\n"));
        assert_eq!(
            row("2026-09-01T00:00:00Z,AmazonBedrock,Usage,1.5x,USD"),
            "Row 2, column line_item_unblended_cost: \"1.5x\" is not an amount. Write a plain \
             number such as 12.34."
        );
        assert_eq!(
            row("first of September,AmazonBedrock,Usage,1.5,USD"),
            "Row 2, column line_item_usage_start_date: \"first of September\" is not a date. \
             Exports write dates such as 2026-09-01."
        );
        assert_eq!(
            row("2026-09-01T00:00:00Z,AmazonBedrock,Bonus,1.5,USD"),
            "Row 2, column line_item_line_item_type: \"Bonus\" is a kind of charge Token \
             Controller does not know, so it cannot tell whether it is usage, a discount or \
             a credit."
        );
        assert_eq!(
            row("2026-09-01T00:00:00Z,AmazonBedrock,Usage,1.5,usd\n\
                 2026-09-02T00:00:00Z,AmazonBedrock,Usage,1.5,EUR"),
            "Row 3, column line_item_currency_code: This row is in EUR, but the rows before \
             are in USD. A bill has one currency, so export one billing account at a time."
        );
        assert_eq!(
            error(
                Cloud::Vertex,
                "service.description,usage_start_time,cost\nVertex AI,2026-09-05,1\n"
            ),
            "Row 2: The export does not say its currency. Include the currency column."
        );
        assert_eq!(
            error(
                Cloud::Vertex,
                "service.description,invoice.month,cost,currency\nVertex AI,Sept,1,USD\n"
            ),
            "Row 2, column invoice.month: \"Sept\" is not an invoice month such as 202609."
        );
        assert_eq!(
            error(
                Cloud::Vertex,
                "service.description,invoice.month,cost,currency,credits\n\
                 Vertex AI,202609,1,USD,\"[{\"\"amount\"\": \"\"x\"\"}]\"\n"
            ),
            "Row 2, column credits: \"[{\\\"amount\\\": \\\"x\\\"}]\" is not a credit amount \
             or a list of credits with amounts."
        );
    }

    #[test]
    fn credit_types_split_into_discounts_and_credits() {
        for discount in [
            "COMMITTED_USAGE_DISCOUNT",
            "COMMITTED_USAGE_DISCOUNT_DOLLAR_BASE",
            "SUSTAINED_USAGE_DISCOUNT",
            "DISCOUNT",
            "Reseller margin",
            "SUBSCRIPTION_BENEFIT",
            "FEE_UTILIZATION_OFFSET",
            "Committed use discount",
        ] {
            assert_eq!(credit_charge(discount), Charge::Discount, "{discount}");
        }
        for credit in ["PROMOTION", "FREE_TIER", "Promotion", ""] {
            assert_eq!(credit_charge(credit), Charge::Credit, "{credit}");
        }
    }

    #[test]
    fn provisioned_throughput_is_the_fee_and_the_rest_is_extra_usage() {
        let november = BillMonth::parse("2026-11").unwrap();
        // gross, net, fee, extra usage, in nanos.
        for (cloud, text, gross, net, fee, extra) in [
            (
                Cloud::Bedrock,
                BEDROCK_PROVISIONED,
                983_400_000_000_i64,
                973_400_000_000_i64,
                950_400_000_000_i64,
                23_000_000_000_i64,
            ),
            (
                Cloud::Vertex,
                VERTEX_PROVISIONED,
                233_000_000_000,
                233_000_000_000,
                200_000_000_000,
                33_000_000_000,
            ),
            (
                Cloud::Foundry,
                FOUNDRY_PROVISIONED,
                1_393_750_000_000,
                1_393_750_000_000,
                1_380_000_000_000,
                13_750_000_000,
            ),
        ] {
            let bill = parse(cloud, text, november).unwrap();
            assert_eq!(bill.gross().nanos(), gross, "{cloud:?}");
            assert_eq!(bill.net().nanos(), net, "{cloud:?}");
            let (fee_part, extra_part) = bill.fee_parts();
            assert_eq!(fee_part.map(Money::nanos), Some(fee), "{cloud:?}");
            assert_eq!(extra_part.map(Money::nanos), Some(extra), "{cloud:?}");
            // The provisioned throughput stays a line of the bill.
            assert!(
                bill.lines().iter().any(|line| line.amount.nanos() == fee),
                "{cloud:?}"
            );
            let uploaded = super::super::UploadedBill::from_pulled(&bill).unwrap();
            assert_eq!(uploaded.amount.nanos(), net);
            assert_eq!(uploaded.fee.map(Money::nanos), Some(fee));
            assert_eq!(uploaded.extra_usage.map(Money::nanos), Some(extra));
            assert_eq!(uploaded.contract_kind, None);
        }
    }

    fn november() -> BillMonth {
        BillMonth::parse("2026-11").unwrap()
    }

    #[test]
    fn the_console_cost_export_is_the_claude_api_bill() {
        let bill = parse(Cloud::AnthropicConsole, CONSOLE, november()).unwrap();
        assert_eq!(bill.provider(), BillProvider::Anthropic);
        assert_eq!(bill.cost_source(), Charging::ApiKey);
        assert_eq!(bill.source_id(), "anthropic_console_export:default:2026-11");
        // cost_usd, in US dollars though no column names a currency; the
        // October row and list_price_usd are left out.
        assert_eq!(bill.currency(), Currency::USD);
        assert_eq!(bill.gross().nanos(), 10_850_000_000);
        assert_eq!(bill.net(), bill.gross());
        assert_eq!(bill.fee_parts(), (None, None));
        let lines = bill.lines();
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[0].date, date!(2026 - 11 - 02));
        assert_eq!(lines[0].workspace.as_deref(), Some("Client work"));
        assert_eq!(lines[0].description, "Claude Haiku 4.5, output_tokens");
        assert_eq!(lines[0].amount.nanos(), 850_000_000);
        // A row with no model, such as web search, is the Claude API's.
        assert_eq!(lines[4].description, "the Claude API");
        assert_eq!(lines[5].date, date!(2026 - 11 - 30));
    }

    #[test]
    fn every_kind_of_console_cost_counts_and_a_total_row_is_left_out() {
        // A download that splits the cost by kind and ends on a total.
        let text = "usage_date_utc,model,billed_usd_token,token_count,billed_usd_web_search\n\
                    2026-11-12,Claude Sonnet 4.6,0.0004,41,0\n\
                    2026-11-13,Claude Opus 4.7,0.0846,\"11,538\",0\n\
                    2026-11-13,--,0,0,0.01\n\
                    Total,,0.0850,\"11,579\",0.01\n";
        let bill = parse(Cloud::AnthropicConsole, text, november()).unwrap();
        assert_eq!(bill.gross().nanos(), 95_000_000);
        let lines = bill.lines();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[3].description, "Web search");
        assert_eq!(lines[3].amount.nanos(), 10_000_000);

        // A kind of cost the Console adds later is usage, not a refusal.
        let text = "usage_date_utc,model,cost_usd,cost_type\n\
                    2026-11-12,Claude Sonnet 4.6,2.00,tokens\n\
                    2026-11-12,,1.00,code_execution\n\
                    2026-11-12,,0.50,something_new\n\
                    2026-11-13,,-0.25,credit\n\
                    2026-11-13,,0.40,tax\n\
                    2026-11-14,,-0.10,volume discount\n";
        let bill = parse(Cloud::AnthropicConsole, text, november()).unwrap();
        assert_eq!(bill.gross().nanos(), 3_500_000_000);
        assert_eq!(bill.credit().nanos(), 250_000_000);
        assert_eq!(bill.discount().nanos(), 100_000_000);
        assert_eq!(bill.net().nanos(), 3_150_000_000);
    }

    #[test]
    fn a_currency_the_console_export_names_wins_over_us_dollars() {
        let text = "usage_date_utc,model,cost (EUR)\n2026-11-12,Claude Sonnet 4.6,2.00\n";
        let bill = parse(Cloud::AnthropicConsole, text, november()).unwrap();
        assert_eq!(bill.currency(), Currency::EUR);
        let text = "usage_date_utc,model,cost,currency\n2026-11-12,Claude Sonnet 4.6,2.00,eur\n";
        let bill = parse(Cloud::AnthropicConsole, text, november()).unwrap();
        assert_eq!(bill.currency(), Currency::EUR);
    }

    #[test]
    fn the_console_usage_export_says_it_holds_no_money() {
        let text = "usage_date_utc,model_version,api_key,workspace,usage_type,context_window,\
                    usage_input_tokens_no_cache,usage_input_tokens_cache_write_5m,\
                    usage_input_tokens_cache_write_1h,usage_input_tokens_cache_read,\
                    usage_output_tokens,web_search_count,inference_geo,speed\n\
                    2026-11-12,claude-sonnet-4-6,ci-key,Default,standard,0-200k,10,0,0,0,5,0,global,standard\n";
        assert_eq!(
            parse(Cloud::AnthropicConsole, text, november())
                .unwrap_err()
                .to_string(),
            "This is the Anthropic Console's usage export: it counts tokens but holds no \
             money. Export the Cost page of the Console instead and upload that file."
        );
        assert_eq!(
            error(
                Cloud::AnthropicConsole,
                "provider,from,to,amount,currency\n"
            ),
            "This is not an Anthropic Console cost export for the Claude API: no row names \
             the columns it needs (usage_date_utc, cost_usd, and one of model)."
        );
        // The same file as a cloud's export is no usage export: it names
        // the columns that cloud needs.
        assert!(error(Cloud::Bedrock, text).starts_with("This is not an AWS"));
    }

    #[test]
    fn a_console_row_that_cannot_be_read_names_its_row_and_column() {
        let header = "usage_date_utc,model,billed_usd_token,billed_usd_web_search\n";
        assert_eq!(
            parse(
                Cloud::AnthropicConsole,
                &format!("{header}2026-11-12,Claude Sonnet 4.6,1,lots\n"),
                november()
            )
            .unwrap_err()
            .to_string(),
            "Row 2, column billed_usd_web_search: \"lots\" is not an amount. Write a plain \
             number such as 12.34."
        );
        assert_eq!(
            parse(
                Cloud::AnthropicConsole,
                &format!("{header}2026-10-12,Claude Sonnet 4.6,1,0\n"),
                november()
            )
            .unwrap_err()
            .to_string(),
            "No row of this export is the Claude API cost in 2026-11. Check that the export \
             covers 2026-11 and includes the Claude API."
        );
    }

    #[test]
    fn a_bill_without_provisioned_throughput_has_no_fee() {
        let bill = parse(Cloud::Bedrock, BEDROCK, september()).unwrap();
        assert_eq!(bill.fee_parts(), (None, None));
        let uploaded = super::super::UploadedBill::from_pulled(&bill).unwrap();
        assert_eq!((uploaded.fee, uploaded.extra_usage), (None, None));
    }
}
