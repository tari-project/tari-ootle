//   Copyright 2022. The Tari Project
//
//   Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//   following conditions are met:
//
//   1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
//   disclaimer.
//
//   2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//   following disclaimer in the documentation and/or other materials provided with the distribution.
//
//   3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//   products derived from this software without specific prior written permission.
//
//   THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//   INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//   DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//   SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//   SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//   WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
//   USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

use tari_template_abi::rust::collections::BTreeMap;
use tari_template_lib::prelude::*;

// A stateless utility template: it exposes only pure free functions over confidential buckets and
// holds no component state, so invoking these functions never creates a component.
#[template(stateless)]
mod ConfidentialUtilities {
    use super::*;

    /// Withdraws from a bucket and returns a new bucket containing the withdrawn funds.
    pub fn take_from_bucket(mut bucket: Bucket, proof: ConfidentialWithdrawProof) -> Bucket {
        bucket.take_confidential(proof)
    }

    /// Joins two buckets into one, returning a new bucket containing the combined value of the same resource.
    pub fn join_buckets(bucket1: Bucket, bucket2: Bucket) -> Bucket {
        bucket1.join(bucket2)
    }

    /// Destroys a bucket and its contents.
    pub fn burn_bucket(bucket: Bucket) {
        bucket.burn();
    }

    /// Destroys a bucket and its contents, proving the value of each commitment it holds.
    pub fn burn_bucket_with_value_proofs(
        bucket: Bucket,
        value_proofs: BTreeMap<PedersenCommitmentBytes, crypto::CommitmentValueProof>,
    ) {
        bucket.burn_with_value_proofs(value_proofs);
    }

    /// Asserts that `bucket` reports non-empty via `Bucket::is_empty`, returning it unchanged.
    pub fn assert_bucket_not_empty(bucket: Bucket) -> Bucket {
        assert!(!bucket.is_empty(), "expected bucket to be non-empty");
        bucket
    }
}
