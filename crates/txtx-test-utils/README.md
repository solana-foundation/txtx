# txtx-test-utils

Testing utilities for txtx runbooks, providing both validation testing and execution testing tools.

## Overview

`txtx-test-utils` consolidates all txtx testing utilities in one place:

### Validation Testing (New)

- **RunbookBuilder**: A fluent API for constructing test runbooks
- **SimpleValidator**: Lightweight validation without execution
- **Validation modes**: HCL-only vs full manifest validation
- **Test assertions**: Helpers for checking validation results

### Execution Testing (Moved from txtx-core)

- **TestHarness**: Full runbook execution with mocked blockchain responses
- **Mock support**: Simulating blockchain interactions
- **Action flow testing**: Testing complete runbook execution paths

## Validation Modes

### 1. HCL-Only Validation (Default)

Basic syntax and semantic validation without manifest checking:

```rust
let result = RunbookBuilder::new()
    .addon("svm", vec![])
    .action("deploy", "svm::deploy_program")
        .input("program", "\"target/deploy/program.so\"")
    .validate();  // Uses HCL validation only
```

This validates:

- ✅ HCL syntax correctness
- ✅ Known addon namespaces
- ✅ Valid action types
- ❌ Does NOT validate: signer references, action outputs, env variables

### 2. Manifest Validation

Full validation including environment variables and input checking:

```rust
let result = RunbookBuilder::new()
    .addon("svm", vec![])
    .action("deploy", "svm::deploy_program")
        .input("authority", "signer.deployer")
    .with_environment("production", vec![
        ("API_KEY", "prod-key"),
        ("API_URL", "https://api.prod.com"),
    ])
    .set_current_environment("production")  // REQUIRED for manifest validation
    .validate();  // Now uses full manifest validation
```

This additionally validates:

- ✅ All `env.*` references have corresponding environment variables
- ✅ Environment inheritance (e.g., "defaults" → "production")
- ✅ CLI input overrides

## Important: Environment Specification

**When using manifest validation, you MUST specify which environment to validate against:**

```rust
// ❌ WRONG: Sets environments but doesn't specify which one
let result = RunbookBuilder::new()
    .with_environment("staging", vec![("API", "staging-api")])
    .with_environment("production", vec![("API", "prod-api")])
    .validate();  // Falls back to HCL-only validation!

// ✅ CORRECT: Explicitly sets the current environment
let result = RunbookBuilder::new()
    .with_environment("staging", vec![("API", "staging-api")])
    .with_environment("production", vec![("API", "prod-api")])
    .set_current_environment("production")  // Required!
    .validate();  // Uses manifest validation for "production"
```

Without specifying an environment, validation can only check against "defaults", which may not include all variables needed for actual environments. This partial validation can give false confidence.

## Builder API

### Basic Structure

```rust
RunbookBuilder::new()
    // Add blockchain configurations
    .addon("svm", vec![("network_id", "\"localnet\"")])
    
    // Add signers
    .signer("deployer", "svm::secret_key", vec![
        ("secret_key", "...")
    ])
    
    // Add actions
    .action("deploy", "svm::deploy_program")
        .input("program", "\"target/deploy/program.so\"")
        .input("authority", "signer.deployer")
    
    // Add outputs
    .output("address", "action.deploy.program_id")
    
    // Validate
    .validate()
```

### Environment and Manifest Support

```rust
// Create a custom manifest
let manifest = create_test_manifest_with_env(vec![
    ("defaults", vec![("BASE_URL", "https://api.test.com")]),
    ("production", vec![("BASE_URL", "https://api.prod.com")]),
]);

RunbookBuilder::new()
    .with_manifest(manifest)
    .set_current_environment("production")
    .validate_with_manifest()  // Explicit manifest validation
```

### CLI Input Overrides

```rust
RunbookBuilder::new()
    .with_environment("test", vec![("KEY", "env-value")])
    .with_cli_input("KEY", "cli-override")  // Overrides env value
    .set_current_environment("test")
    .validate()
```

## Assertions

```rust
use txtx_test_utils::{assert_validation_error, assert_validation_passes};

// Check for specific errors
assert_validation_error!(result, "undefined signer");

// Ensure validation passes
assert_validation_passes!(result);
```

## Advanced: Linter Validation

For linter-level validation (requires txtx-cli), implement the `RunbookBuilderExt` trait:

```rust
impl RunbookBuilderExt for RunbookBuilder {
    fn validate_with_linter_impl(...) -> ValidationResult {
        // Use RunbookAnalyzer from txtx-cli
    }
}

// Then use:
result.validate_with_linter(manifest, Some("production".to_string()));
```

## Execution Testing with TestHarness

For testing full runbook execution (moved from txtx-core):

```rust
use txtx_test_utils::TestHarness;

// Create test harness
let mut harness = TestHarness::new(/* ... */);

// Start runbook execution
harness.start_runbook(runbook, addons, inputs);

// Test execution flow
let event = harness.receive_event();
harness.expect_action_item_request(|req| {
    assert_eq!(req.action_type, "svm::deploy_program");
});

// Mock blockchain response
harness.send(ActionItemResponse {
    status: ActionItemStatus::Executed,
    outputs: vec![("program_id", "11111111111111111111111111111111")],
});

// Verify completion
harness.expect_runbook_complete();
```

## When to Use Each Tool

### Use RunbookBuilder + SimpleValidator when

- Testing validation logic (syntax, semantics, references)
- Writing unit tests for runbook structure
- Testing error messages and validation rules
- You don't need to execute the runbook

### Use TestHarness when

- Testing full runbook execution flow
- Testing action sequencing and dependencies
- Testing with mocked blockchain responses
- Integration testing with multiple actions

## Testing Best Practices

1. **For validation tests:**
   - Always specify environment for manifest validation
   - Use appropriate validation mode (HCL-only vs manifest)
   - Test both positive and negative cases
   - Use CLI inputs for testing override behavior

2. **For execution tests:**
   - Use TestHarness for full execution flow
   - Mock external blockchain calls appropriately
   - Test error handling and recovery paths
   - Verify action outputs and state transitions

3. **General practices:**
   - Keep validation and execution tests separate
   - Use descriptive test names
   - Test edge cases and error conditions
   - Document complex test scenarios
