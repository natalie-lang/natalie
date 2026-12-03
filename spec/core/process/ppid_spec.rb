require_relative '../../spec_helper'

describe "Process.ppid" do
  platform_is_not :windows do
    it "returns the process id of the parent of this process" do
      NATFIXME 'returns the process id of the parent of this process', exception: SpecFailedException do
        ruby_exe("puts Process.ppid").should == "#{Process.pid}\n"
      end
    end
  end
end
