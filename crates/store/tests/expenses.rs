//! Expenses (doc 14): only paid ones are money, approval above a limit, cash from a drawer, monthly bills made once,
//! and an account move that becomes an expense. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_store::repo::expenses::{self, Asked, ExpenseIn, MonthlyIn, Pay, Who};
use clinicflow_store::repo::{accounts, cash, demo};
use clinicflow_store::{Db, StoreError, day_of, now_ms, today};

async fn fresh() -> (Db, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-expenses-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    demo::seed(&db).await.unwrap();
    (db, dir)
}

async fn one(db: &Db, sql: &str) -> String {
    sqlx::query_scalar(sql).fetch_one(db.pool()).await.unwrap()
}

async fn bank(db: &Db) -> i64 {
    accounts::balances(db).await.unwrap().iter().find(|a| a.account.id == "bank").unwrap().balance
}

fn all() -> Asked {
    Asked { from: today(), to: today(), ..Default::default() }
}

struct Desk {
    db: Db,
    clerk: Who,
    boss: Who,
    clinic: String,
}

impl Desk {
    fn bill(&self, amount: i64) -> ExpenseIn {
        ExpenseIn { clinic_id: self.clinic.clone(), category: "Rent".into(), paid_to: Some("Mr. Hamza".into()), amount, ..Default::default() }
    }
    async fn add(&self, who: &Who, e: &ExpenseIn) -> Result<expenses::Expense, StoreError> {
        let mut tx = self.db.begin().await?;
        let r = expenses::add(&mut tx, who, e).await?;
        tx.commit().await?;
        Ok(r)
    }
}

async fn desk() -> (Desk, std::path::PathBuf) {
    let (db, dir) = fresh().await;
    let clinic = one(&db, "SELECT id FROM clinics ORDER BY created_at LIMIT 1").await;
    let clerk = Who { id: one(&db, "SELECT id FROM users WHERE email = 'reception@demo'").await, clinics: None, approver: false };
    let boss = Who { id: one(&db, "SELECT id FROM users WHERE email = 'admin@demo'").await, clinics: None, approver: true };
    (Desk { db, clerk, boss, clinic }, dir)
}

#[tokio::test]
async fn only_paid_is_money() {
    let (d, dir) = desk().await;
    let start = bank(&d.db).await;

    // A bill to pay changes no balance; paying it does.
    let due = d.add(&d.clerk, &ExpenseIn { due_day: Some("2020-01-05".into()), ..d.bill(500_000) }).await.unwrap();
    assert_eq!(due.status, "to_pay");
    assert_eq!(bank(&d.db).await, start);
    let b = expenses::board(&d.db, &d.clerk, &all()).await.unwrap();
    assert_eq!((b.to_pay, b.overdue, b.spent), (500_000, 500_000, 0));
    assert_eq!(b.owed[0].name, "Mr. Hamza");

    let from_bank = Pay { account: "bank".into(), day: None };
    let mut tx = d.db.begin().await.unwrap();
    expenses::pay(&mut tx, &d.clerk, &due.id, &from_bank).await.unwrap();
    // Not twice.
    assert!(matches!(expenses::pay(&mut tx, &d.clerk, &due.id, &from_bank).await, Err(StoreError::Conflict(_))));
    tx.commit().await.unwrap();
    assert_eq!(bank(&d.db).await, start - 500_000);
    let b = expenses::board(&d.db, &d.clerk, &all()).await.unwrap();
    assert_eq!((b.to_pay, b.spent, b.by_category[0].amount), (0, 500_000, 500_000));

    // Once paid, the amount stays, and only an administrator cancels it: the money is back.
    let mut tx = d.db.begin().await.unwrap();
    assert!(expenses::change(&mut tx, &d.boss, &due.id, &d.bill(1)).await.is_err());
    assert!(expenses::cancel(&mut tx, &d.clerk, &due.id, "Wrong").await.is_err());
    assert!(expenses::cancel(&mut tx, &d.boss, &due.id, "  ").await.is_err());
    expenses::cancel(&mut tx, &d.boss, &due.id, "Written twice").await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(bank(&d.db).await, start);

    // What cannot be right is refused.
    for bad in [
        d.bill(0),
        ExpenseIn { category: "Gold".into(), ..d.bill(100) },
        ExpenseIn { clinic_id: String::new(), ..d.bill(100) },
        ExpenseIn { gst_amount: Some(200), ..d.bill(100) },
        ExpenseIn { pay: Some(Pay { account: "nowhere".into(), day: None }), ..d.bill(100) },
        ExpenseIn { pay: Some(Pay { account: "bank".into(), day: Some("2999-01-01".into()) }), ..d.bill(100) },
    ] {
        assert!(matches!(d.add(&d.clerk, &bad).await, Err(StoreError::Invalid(_))), "{bad:?}");
    }

    // Someone at another clinic sees nothing of it.
    let other = Who { clinics: Some(vec!["elsewhere".into()]), ..d.boss.clone() };
    assert!(d.add(&other, &d.bill(100)).await.is_err());
    assert!(expenses::board(&d.db, &other, &all()).await.unwrap().rows.is_empty());
    let mut tx = d.db.begin().await.unwrap();
    assert!(matches!(expenses::pay(&mut tx, &other, &due.id, &from_bank).await, Err(StoreError::NotFound)));
    drop(tx);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn large_ones_are_approved_first() {
    let (d, dir) = desk().await;
    let mut tx = d.db.begin().await.unwrap();
    expenses::set_limit(&mut tx, 1_000_000).await.unwrap();
    tx.commit().await.unwrap();
    let now = Some(Pay { account: "bank".into(), day: None });

    assert!(matches!(d.add(&d.clerk, &ExpenseIn { pay: now.clone(), ..d.bill(1_000_001) }).await, Err(StoreError::Conflict(_))));
    assert_eq!(d.add(&d.clerk, &ExpenseIn { pay: now.clone(), ..d.bill(1_000_000) }).await.unwrap().status, "paid");
    assert_eq!(d.add(&d.boss, &ExpenseIn { pay: now.clone(), ..d.bill(2_000_000) }).await.unwrap().status, "paid");

    let big = d.add(&d.clerk, &d.bill(2_000_000)).await.unwrap();
    assert_eq!(big.status, "to_approve");
    let told: i64 =
        sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM app_notifications WHERE type = 'expense.approve'").fetch_one(d.db.pool()).await.unwrap();
    assert!(told > 0);
    let mut tx = d.db.begin().await.unwrap();
    assert!(expenses::pay(&mut tx, &d.boss, &big.id, now.as_ref().unwrap()).await.is_err());
    assert!(expenses::decide(&mut tx, &d.clerk, &big.id, true, "").await.is_err());
    assert!(expenses::decide(&mut tx, &d.boss, &big.id, false, "").await.is_err());
    expenses::decide(&mut tx, &d.boss, &big.id, true, "").await.unwrap();
    assert!(expenses::decide(&mut tx, &d.boss, &big.id, true, "").await.is_err());
    // An approved bill that grows waits again.
    assert_eq!(expenses::change(&mut tx, &d.clerk, &big.id, &d.bill(2_000_000)).await.unwrap().status, "to_pay");
    assert_eq!(expenses::change(&mut tx, &d.clerk, &big.id, &d.bill(3_000_000)).await.unwrap().status, "to_approve");
    tx.commit().await.unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn cash_from_a_drawer() {
    let (d, dir) = desk().await;
    let drawer = Some(Pay { account: "drawer".into(), day: None });
    let mut tx = d.db.begin().await.unwrap();
    sqlx::query("UPDATE cash_shifts SET status = 'closed'").execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    assert!(d.add(&d.clerk, &ExpenseIn { pay: drawer.clone(), ..d.bill(100) }).await.is_err());

    let mut tx = d.db.begin().await.unwrap();
    cash::open(&mut tx, &d.clerk.id, &d.clinic, 100_000).await.unwrap();
    tx.commit().await.unwrap();
    assert!(d.add(&d.clerk, &ExpenseIn { pay: drawer.clone(), ..d.bill(100_001) }).await.is_err());
    let e = d.add(&d.clerk, &ExpenseIn { pay: drawer, ..d.bill(40_000) }).await.unwrap();
    let now = cash::current(&d.db, &d.clerk.id).await.unwrap().unwrap();
    assert_eq!((now.sums.petty, now.sums.expected), (40_000, 60_000));

    // Cancelled while the drawer is open: the cash is in it again. Once it is counted, no more.
    let mut tx = d.db.begin().await.unwrap();
    expenses::cancel(&mut tx, &d.boss, &e.id, "Not bought").await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(cash::current(&d.db, &d.clerk.id).await.unwrap().unwrap().sums.expected, 100_000);
    let e = d.add(&d.clerk, &ExpenseIn { pay: Some(Pay { account: "drawer".into(), day: None }), ..d.bill(10_000) }).await.unwrap();
    let mut tx = d.db.begin().await.unwrap();
    cash::close(&mut tx, &d.clerk.id, &cash::CloseIn { counted: 90_000, reason: None }).await.unwrap();
    assert!(matches!(expenses::cancel(&mut tx, &d.boss, &e.id, "Late").await, Err(StoreError::Conflict(_))));
    tx.commit().await.unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn monthly_bills_are_made_once() {
    let (d, dir) = desk().await;
    let rent = MonthlyIn { clinic_id: d.clinic.clone(), category: "Rent".into(), amount: 2_500_000, due_date: 5, is_active: true, ..Default::default() };
    let mut tx = d.db.begin().await.unwrap();
    assert!(expenses::save_monthly(&mut tx, &d.boss, &MonthlyIn { due_date: 31, ..rent.clone() }).await.is_err());
    let id = expenses::save_monthly(&mut tx, &d.boss, &rent).await.unwrap();
    tx.commit().await.unwrap();
    let count = async || -> i64 {
        sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM expenses WHERE source = 'recurring' AND status <> 'cancelled'")
            .fetch_one(d.db.pool())
            .await
            .unwrap()
    };
    assert_eq!(count().await, 1);

    // The worker makes it no second time, and one that was cancelled does not come back.
    assert_eq!(expenses::sweep(&d.db, now_ms()).await.unwrap(), 0);
    let made = one(&d.db, "SELECT id FROM expenses WHERE source = 'recurring'").await;
    let mut tx = d.db.begin().await.unwrap();
    expenses::cancel(&mut tx, &d.clerk, &made, "Closed this month").await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(expenses::sweep(&d.db, now_ms()).await.unwrap(), 0);
    assert_eq!(count().await, 0);

    // The server was off for some weeks: each month gets its own.
    let later = now_ms() + 62 * 86_400_000;
    let month = |d: &str| d[..4].parse::<usize>().unwrap() * 12 + d[5..7].parse::<usize>().unwrap();
    let months = month(&day_of(later)) - month(&today());
    assert!(months >= 2);
    assert_eq!(expenses::sweep(&d.db, later).await.unwrap(), months);

    // Stopped: no more.
    let mut tx = d.db.begin().await.unwrap();
    expenses::save_monthly(&mut tx, &d.boss, &MonthlyIn { id: Some(id), is_active: false, ..rent }).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(expenses::sweep(&d.db, now_ms() + 124 * 86_400_000).await.unwrap(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_move_becomes_an_expense() {
    let (d, dir) = desk().await;
    let mut tx = d.db.begin().await.unwrap();
    let out = accounts::MoveIn { from: "bank".into(), to: String::new(), amount: 700_000, day: today(), note: "Rent".into(), reference: String::new() };
    let id = accounts::move_money(&mut tx, &out, &d.boss.id).await.unwrap();
    tx.commit().await.unwrap();
    let after = bank(&d.db).await;
    let mut tx = d.db.begin().await.unwrap();
    assert!(expenses::from_move(&mut tx, &d.clerk, &id, &d.clinic, "Rent").await.is_err());
    expenses::from_move(&mut tx, &d.boss, &id, &d.clinic, "Rent").await.unwrap();
    // Not twice.
    assert!(expenses::from_move(&mut tx, &d.boss, &id, &d.clinic, "Rent").await.is_err());
    tx.commit().await.unwrap();
    assert_eq!(bank(&d.db).await, after);
    assert_eq!(expenses::board(&d.db, &d.boss, &all()).await.unwrap().spent, 700_000);
    let _ = std::fs::remove_dir_all(dir);
}
