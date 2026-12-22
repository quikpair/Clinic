# 14 — Expenses module

Module key `expenses`. Simple money-out tracking so the owner sees real profit per clinic.

## 1. What it covers
- **Expense entry:** date, clinic, category, paid to, amount, GST (optional), paid from (cash, bank, UPI), note,
  **photo of the bill** (stored through the storage router, doc 04). Takes 15 seconds on the phone.
- **Categories** (editable): rent, electricity, water, internet, staff salary (filled by payroll, doc 13), doctor
  payouts, medical consumables, lab reagents, X-ray film/contrast, equipment repair and AMC, cleaning, printing,
  marketing (ads), software, bank charges, other.
- **Recurring expenses:** rent, internet, AMC — created each month by themselves, *Mark paid*.
- **Petty cash book** per clinic: opening, cash in (from collection), cash out (expenses), closing; matches the
  reception day close.
- **Approval** (optional): above an amount set by the owner, the expense waits for clinic admin approval (app or WhatsApp).
- **Vendors** with dues and payments (equipment suppliers, landlord, lab outsourcing partners).
- Pharmacy and lab purchases stay in their own modules but show in the expense reports.

## 2. Reports
- **Profit view:** income (billing, pharmacy, lab, scans) − expenses, by month and by clinic.
- Expenses by category / vendor / clinic, month-on-month, cash vs bank, export to Excel for the accountant.

## 3. Permissions
`expenses.create`, `expenses.approve`, `expenses.reports`, `expenses.settings`.
