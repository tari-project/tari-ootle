//   Copyright 2025 The Tari Project
//   SPDX-License-Identifier: BSD-3-Clause

use std::{
    num::NonZeroU64,
    task::{Context, Poll, ready},
    time::Duration,
};

use tari_ootle_common_types::Epoch;
use tari_sidechain::FixedHash;

use crate::configured::{EpochTicker, EpochTickerData};

#[derive(Debug)]
pub struct RealTimeEpochTicker {
    base_time: time::OffsetDateTime,
    epoch_time_secs: NonZeroU64,
    initial_epoch: Epoch,
    interval: Option<tokio::time::Interval>,
    epoch: Epoch,
}

impl RealTimeEpochTicker {
    pub fn new(initial_epoch: Epoch, base_time: time::OffsetDateTime, start_epoch: Epoch) -> Self {
        Self {
            interval: Some({
                let mut interval = tokio::time::interval(Duration::from_secs(1));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Burst);
                interval
            }),
            epoch_time_secs: NonZeroU64::new(120).expect("Non zero"),
            initial_epoch,
            base_time,
            epoch: start_epoch,
        }
    }

    pub fn disable_ticks(mut self) -> Self {
        self.interval = None;
        self
    }

    pub fn with_epoch_time_secs(mut self, epoch_time_secs: NonZeroU64) -> Self {
        self.epoch_time_secs = epoch_time_secs;
        self
    }

    fn calc_current_epoch(&self) -> Epoch {
        let now = time::OffsetDateTime::now_utc();
        let elapsed_secs = (now - self.base_time).whole_seconds().max(0) as u64 / self.epoch_time_secs;
        Epoch(elapsed_secs)
    }

    fn increment_epoch(&mut self) -> Epoch {
        let epoch = self.epoch;
        self.epoch += Epoch(1);
        epoch
    }
}

impl EpochTicker for RealTimeEpochTicker {
    fn poll_tick(&mut self, cx: &mut Context) -> Poll<Option<EpochTickerData>> {
        loop {
            let target_epoch = if self.interval.is_some() {
                self.calc_current_epoch().max(self.initial_epoch)
            } else {
                self.initial_epoch
            };
            if target_epoch >= self.epoch {
                let epoch = self.increment_epoch();
                let epoch_hash = calc_static_epoch_hash(epoch);
                return Poll::Ready(Some(EpochTickerData {
                    epoch,
                    epoch_hash,
                    // Catching up
                    done_for_now: target_epoch == epoch,
                }));
            }

            let Some(interval_mut) = self.interval.as_mut() else {
                return Poll::Pending;
            };
            ready!(interval_mut.poll_tick(cx));
        }
    }
}
fn calc_static_epoch_hash(epoch: Epoch) -> FixedHash {
    const U64_SIZE: usize = size_of::<u64>();
    const HASH_SIZE: usize = FixedHash::byte_size();
    let mut epoch_hash = [0u8; HASH_SIZE];
    epoch_hash[HASH_SIZE - U64_SIZE..].copy_from_slice(&epoch.to_be_bytes());
    epoch_hash.into()
}

#[cfg(test)]
mod tests {
    use std::{future::poll_fn, task::Waker, time::Duration};

    use tokio::time::timeout;

    use super::*;

    #[tokio::test]
    async fn it_ticks_according_to_relative_time() {
        let base_time = time::OffsetDateTime::now_utc();
        let mut ticker =
            RealTimeEpochTicker::new(Epoch(0), base_time, Epoch(0)).with_epoch_time_secs(1.try_into().unwrap());

        // done_for_now depends on scheduler latency against the wall clock, so only the epoch sequence is asserted
        for i in 0..5 {
            let res = timeout(Duration::from_secs(10), poll_fn(|cx| ticker.poll_tick(cx)))
                .await
                .expect("elapsed")
                .unwrap();
            assert_eq!(res.epoch, Epoch(i));
            assert_eq!(res.epoch_hash, calc_static_epoch_hash(Epoch(i)));
        }
    }

    #[tokio::test]
    async fn it_catches_up_to_current_epoch() {
        let base_time = time::OffsetDateTime::now_utc() - time::Duration::seconds(1000);
        let mut ticker =
            RealTimeEpochTicker::new(Epoch(500), base_time, Epoch(5)).with_epoch_time_secs(1.try_into().unwrap());

        for i in 5..1002 {
            let res = timeout(Duration::from_secs(10), poll_fn(|cx| ticker.poll_tick(cx))).await;
            assert_eq!(
                res,
                Ok(Some(EpochTickerData {
                    epoch: Epoch(i),
                    epoch_hash: calc_static_epoch_hash(Epoch(i)),
                    done_for_now: i >= 1000
                }))
            );
        }
    }

    mod config_test {
        use super::*;
        use crate::configured::Config;

        #[tokio::test]
        #[ignore = "Not for testing, use to simulate the result of a real config file."]
        async fn check_config_file() {
            let mut file = std::fs::File::open("../../data/ec.json").unwrap();
            let config = serde_json::from_reader::<_, Config>(&mut file).unwrap();
            let mut ticker = RealTimeEpochTicker::new(config.initial_epoch, config.base_time, Epoch(128))
                .with_epoch_time_secs(config.epoch_time.unwrap().as_secs().try_into().unwrap());
            let current = ticker.calc_current_epoch();
            eprintln!("current: {:?}", current);

            loop {
                let res = poll_fn(|cx| ticker.poll_tick(cx)).await;
                eprintln!("res: {:?}", res);
            }
        }
    }

    /// An initial epoch ahead of the wall clock is reached quickly, and the ticker then waits for the wall clock.
    #[tokio::test]
    async fn it_emits_up_to_an_initial_epoch_ahead_of_the_wall_clock_and_then_waits() {
        let base_time = time::OffsetDateTime::now_utc();
        let mut ticker =
            RealTimeEpochTicker::new(Epoch(10), base_time, Epoch(0)).with_epoch_time_secs(1_000.try_into().unwrap());

        for i in 0..=10 {
            let res = timeout(Duration::from_secs(10), poll_fn(|cx| ticker.poll_tick(cx)))
                .await
                .expect("elapsed");
            assert_eq!(
                res,
                Some(EpochTickerData {
                    epoch: Epoch(i),
                    epoch_hash: calc_static_epoch_hash(Epoch(i)),
                    done_for_now: i == 10,
                })
            );
        }

        let next = timeout(Duration::from_secs(3), poll_fn(|cx| ticker.poll_tick(cx))).await;
        assert!(next.is_err(), "epoch 11 is not due for 11,000 seconds, got {next:?}");
    }

    #[tokio::test]
    async fn it_stays_on_the_current_epoch_of_base_time_in_future() {
        let base_time = time::OffsetDateTime::now_utc() + time::Duration::seconds(1);
        let mut ticker =
            RealTimeEpochTicker::new(Epoch(0), base_time, Epoch(1)).with_epoch_time_secs(1.try_into().unwrap());

        for i in 0..3 {
            let res = timeout(Duration::from_secs(10), poll_fn(|cx| ticker.poll_tick(cx)))
                .await
                .expect("elapsed")
                .unwrap();
            assert_eq!(res.epoch, Epoch(i + 1));
        }
    }

    #[tokio::test]
    async fn it_stops_at_initial_epoch_when_calculated_epoch_is_behind() {
        let base_time = time::OffsetDateTime::now_utc();
        let mut ticker = RealTimeEpochTicker::new(Epoch(3), base_time, Epoch(0)).disable_ticks();
        let mut cx = Context::from_waker(Waker::noop());

        for i in 0..=3 {
            assert_eq!(
                ticker.poll_tick(&mut cx),
                Poll::Ready(Some(EpochTickerData {
                    epoch: Epoch(i),
                    epoch_hash: calc_static_epoch_hash(Epoch(i)),
                    done_for_now: i == 3,
                }))
            );
        }

        assert_eq!(ticker.poll_tick(&mut cx), Poll::Pending);
    }

    #[tokio::test]
    async fn it_stops_at_initial_epoch_when_ticks_disabled_and_base_time_is_in_the_past() {
        let base_time = time::OffsetDateTime::now_utc() - time::Duration::seconds(1000);
        let mut ticker = RealTimeEpochTicker::new(Epoch(3), base_time, Epoch(0)).disable_ticks();
        let mut cx = Context::from_waker(Waker::noop());

        for i in 0..=3 {
            assert_eq!(
                ticker.poll_tick(&mut cx),
                Poll::Ready(Some(EpochTickerData {
                    epoch: Epoch(i),
                    epoch_hash: calc_static_epoch_hash(Epoch(i)),
                    done_for_now: i == 3,
                }))
            );
        }

        assert_eq!(ticker.poll_tick(&mut cx), Poll::Pending);
    }
}
