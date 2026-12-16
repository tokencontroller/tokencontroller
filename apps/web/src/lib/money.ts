import type { Money } from "@/api/contract";

// Money arrives in whole nano-units (ADR 0004). It is added up as BigInt and
// rounded to the currency's minor unit only when shown or exported.

export const NANOS_PER_UNIT = 1_000_000_000n;

export function nanosOf(money: Money): bigint {
  return BigInt(money.nanos);
}

export function money(nanos: bigint, currency: string): Money {
  return { nanos: nanos.toString(), currency };
}

export function sum(amounts: Money[], currency: string): Money {
  let total = 0n;
  for (const amount of amounts) total += nanosOf(amount);
  return money(total, currency);
}

export function minorDigits(currency: string): number {
  return new Intl.NumberFormat("en", { style: "currency", currency }).resolvedOptions()
    .maximumFractionDigits ?? 2;
}

/** Rounds half away from zero to the currency's minor unit, as the core does. */
export function toMinorUnits(amount: Money): bigint {
  const step = NANOS_PER_UNIT / 10n ** BigInt(minorDigits(amount.currency));
  const nanos = nanosOf(amount);
  const whole = nanos / step;
  const rest = nanos % step;
  const twice = (rest < 0n ? -rest : rest) * 2n;
  if (twice >= step) return nanos < 0n ? whole - 1n : whole + 1n;
  return whole;
}

/** The amount as a plain decimal string in major units, such as `212.40`. */
export function toDecimal(amount: Money): string {
  const digits = minorDigits(amount.currency);
  const minor = toMinorUnits(amount);
  const negative = minor < 0n;
  const text = (negative ? -minor : minor).toString().padStart(digits + 1, "0");
  const major = digits === 0 ? text : `${text.slice(0, -digits)}.${text.slice(-digits)}`;
  return negative ? `-${major}` : major;
}

/**
 * The amount as the service writes it: `toDecimal`, except that an amount
 * that is not zero but rounds to zero keeps two significant digits, such as
 * `0.0042`, so a small cost never reads as no cost.
 */
export function toWireDecimal(amount: Money): string {
  const nanos = nanosOf(amount);
  if (nanos === 0n || toMinorUnits(amount) !== 0n) return toDecimal(amount);
  const negative = nanos < 0n;
  const size = negative ? -nanos : nanos;
  const digits = size.toString().length;
  const step = digits > 2 ? 10n ** BigInt(digits - 2) : 1n;
  const whole = size / step;
  const kept = (size % step) * 2n >= step ? whole + 1n : whole;
  const text = (kept * step).toString().padStart(10, "0");
  const decimal = `${text.slice(0, -9)}.${text.slice(-9)}`.replace(/0+$/, "");
  return negative ? `-${decimal}` : decimal;
}

/** Parses a typed amount such as `1,500.00` into money. Returns null if it is not a number. */
export function parseAmount(text: string, currency: string): Money | null {
  const clean = text.replace(/[,\s]/g, "");
  const match = /^(-?)(\d+)(?:\.(\d{0,9}))?$/.exec(clean);
  if (!match) return null;
  const [, sign, whole = "0", fraction = ""] = match;
  const nanos = BigInt(whole) * NANOS_PER_UNIT + BigInt(fraction.padEnd(9, "0"));
  return money(sign === "-" ? -nanos : nanos, currency);
}

/**
 * A decimal string from the service, such as `-41.87` or `1500.00`, as money.
 * The service sends amounts as decimal strings with their currency beside them.
 */
export function fromDecimal(decimal: string, currency: string): Money {
  const value = parseAmount(decimal, currency);
  if (!value) throw new Error(`The service sent ${JSON.stringify(decimal)} as an amount.`);
  return value;
}

const formatters = new Map<string, Intl.NumberFormat>();

/** Money as people read it, such as `$212.40`; a cost under a cent keeps its digits, such as `$0.0042`. */
export function formatMoney(amount: Money, options: { signed?: boolean } = {}): string {
  const text = toWireDecimal(amount);
  const small = text !== toDecimal(amount);
  const key = `${amount.currency}:${options.signed ? "s" : ""}:${small ? "small" : ""}`;
  let formatter = formatters.get(key);
  if (!formatter) {
    formatter = new Intl.NumberFormat("en-US", {
      style: "currency",
      currency: amount.currency,
      signDisplay: options.signed ? "exceptZero" : "auto",
      ...(small ? { maximumFractionDigits: 9 } : {}),
    });
    formatters.set(key, formatter);
  }
  // Intl takes a decimal string, so no float ever holds the amount.
  return formatter.format(text as unknown as number).replace("-", "−");
}

/** Basis points as a percentage, such as `95%` or `3.1%`. */
export function formatShare(basisPoints: number): string {
  const percent = basisPoints / 100;
  return `${Number.isInteger(percent) || Math.abs(percent) >= 10 ? Math.round(percent) : percent.toFixed(1)}%`;
}

/** `part` as basis points of `whole`. */
export function shareOf(part: Money, whole: Money): number {
  const total = nanosOf(whole);
  if (total === 0n) return 0;
  return Number((nanosOf(part) * 10000n) / total);
}
