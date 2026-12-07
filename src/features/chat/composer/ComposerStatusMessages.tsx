import { HarnessSignInPart } from "../lazyParts";
import { Notice } from "../../../ui/Notice";
import type { ComposerStatusNoticeProps } from "./chatComposerRegionProps";
import { ComposerNoticeFrame } from "./ComposerNoticeFrame";

export function ComposerStatusMessages({
  chatError,
  signInHarness = null,
  authRecovery,
  ...props
}: ComposerStatusNoticeProps) {
  return (
    <ComposerNoticeFrame
      {...props}
      chatError={signInHarness ? null : chatError}
    >
      {authRecovery ? (
        <HarnessSignInPart
          part="HarnessSignInRecovery"
          recovery={authRecovery}
          refusal={
            signInHarness ? (
              <Notice
                identity={`sign-in:${authRecovery.scope}`}
                severity="blocking"
                message={
                  <HarnessSignInPart
                    part="SignInRequiredMessage"
                    harness={signInHarness}
                  />
                }
              />
            ) : null
          }
          fallback={
            signInHarness && chatError ? (
              <Notice
                identity={`sign-in:${authRecovery.scope}`}
                severity="blocking"
                message={chatError.message}
              />
            ) : null
          }
        />
      ) : null}
    </ComposerNoticeFrame>
  );
}
