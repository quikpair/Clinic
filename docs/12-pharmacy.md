# 12 — Pharmacy module (purchase, stock, sale)

Module key `pharmacy` (needs `billing`). Behaviour carries over from today's ClinicFlow (`Clinic-Backend/docs/pharmacy.md`);
the stock engine follows the Billing app's proven design (append-only ledger + batches). Works fully offline on the hub.

## 1. Masters
- **Medicines:** generic name, brand, strength, form (tablet, syrup, injection…), pack (strip of 10), unit for sale
  (strip / tablet), HSN, GST %, schedule (H, H1, X, narcotic), rack/shelf, reorder level, substitutes (same generic).
- **Suppliers:** name, GSTIN, drug licence no., phone, credit days, opening balance.
- Import medicines from Excel; barcode on strips where available.

## 2. Buying
| Step | What |
|---|---|
| Purchase order (optional) | Pick supplier, medicines, quantities; *Suggest* fills items below reorder level from last 30 days' sales |
| **Goods received / purchase bill** | Supplier bill no. and date; per line: batch, expiry, MRP, purchase rate, free qty, discount, GST → stock goes in by batch |
| Purchase return | Return expired or damaged batches to the supplier; debit note |
| Supplier payments | Paid / due per supplier, ageing, credit days |

## 3. Stock
- **Batch-wise stock** (batch + expiry + MRP + cost). Every movement is a ledger row: purchase, sale, return, transfer,
  adjustment, expiry write-off. Stock on hand = sum of the ledger; never edited directly.
- **Selling picks the batch that expires first** (FEFO), staff can change it.
- Alerts: below reorder level, expiring in 30/60/90 days, expired (blocked from sale).
- Stock count (physical check) with differences posted as adjustments; transfers between clinics/branch stores.

## 4. Selling
- **From the doctor's prescription:** the pharmacist's screen lists *Prescriptions waiting*; tap one → medicines and
  quantities already filled (dose × days) → choose batch → bill → print/WhatsApp. Substitute with the same generic when
  out of stock.
- **Counter sale** without prescription (OTC), with patient optional. Schedule H/H1 items ask for the prescription
  and doctor name and go into the **H1 register**.
- Payment: cash, UPI, card, credit (patient account); one bill can mix consultation, lab and medicines when the clinic
  wants a single bill (Billing module).
- Sales return (with batch back to stock), discounts by rule, rounding.

## 5. Reports
Sales by day/medicine/doctor, purchase register, GST (GSTR-1 / 3B figures), stock value, expiry list, fast/slow movers,
profit by medicine (sale − FIFO cost), supplier dues, H1 / narcotic registers.

## 6a. Counter screen (same layout as the Billing app's counter)

Mock-up: [mockups/pharmacy-counter.html](mockups/pharmacy-counter.html) (Desktop / Tablet / Phone).

- **Top band:** Prescriptions button with a count (F6), one search box for name, generic or barcode scan (F3), register
  status, bills kept for later.
- **Prescriptions sidebar** (left on desktop, a drawer on tablet and phone): every prescription a doctor finishes
  appears here at once, newest marked *New*, the button flashes. Waiting / Billed today. Tap one → its medicines fill
  the bill with quantity from dose × days and the batch that expires first; the patient is set. If a bill is already
  open it is kept for later, nothing is lost.
- **Bill lines:** #, medicine with dose, batch, expiry and stock; quantity − / + with strips shown; rate per tablet;
  amount; remove. A medicine the doctor wrote as typed waits for the pharmacist to choose what to give (Pay stays off
  until then).
- **Money panel** (right on desktop, bottom on tablet and phone): subtotal, discount (None / 5 % / 10 %), round off,
  GST included, patient's last purchase and account due; big total; **Keep for later (F8)** and **Pay (F9)**.
- **Collect payment** sheet as in the Billing app: amount to collect, Cash / UPI (QR) / Card / Patient account,
  cash given with Exact and quick notes, change to give, **Bill and print**, WhatsApp the bill.
- **Tablet:** bill on the left, medicine tiles by group (BP, Sugar, Fever…) on the right for fast tapping.
  **Phone:** search on top, bill, total and Pay fixed at the bottom.
- The patient-page Pharmacy tabs (doc 06 §2b) stay for looking at one patient; the counter is where billing happens.

## 6. Screens (same simple pattern as doc 10)
Pharmacist dashboard: counts (prescriptions waiting, low stock, expiring soon, sales today) → list on the left →
work in the middle → fixed action bar (*Bill and print*). Purchase entry is a fast keyboard grid on desktop
(Tab across batch, expiry, qty, rate) and a scan-and-fill form on tablet.

Mock-up: [mockups/patient.html](mockups/patient.html), Person: Pharmacy.

## 7. Permissions
`pharmacy.sell`, `pharmacy.return`, `pharmacy.purchase`, `pharmacy.stock.adjust`, `pharmacy.reports`,
`pharmacy.settings`. Price below cost or stock adjustment needs the in-charge.
