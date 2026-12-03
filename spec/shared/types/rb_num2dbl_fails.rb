#
# Shared tests for rb_num2dbl related conversion failures.
#
# Usage example:
#   it_behaves_like :rb_num2dbl_fails, nil, -> v { o = A.new; o.foo(v) }
#

describe :rb_num2dbl_fails, shared: true do
  it "fails if string is provided" do
    NATFIXME 'fails if string is provided', exception: SpecFailedException, condition: ['Queue operations with timeout fails if string is provided', 'SizedQueue operations with timeout fails if string is provided'].include?(MSpec.current.state.description), message: 'but got: TypeError' do
      -> { @object.call("123") }.should raise_consistent_error(TypeError, "no implicit conversion of String into Float")
    end
  end

  it "fails if boolean is provided" do
    NATFIXME 'fails if boolean is provided', exception: SpecFailedException, condition: ['Queue operations with timeout fails if boolean is provided', 'SizedQueue operations with timeout fails if boolean is provided'].include?(MSpec.current.state.description), message: 'but got: TypeError' do
      -> { @object.call(true) }.should raise_consistent_error(TypeError, "no implicit conversion of true into Float")
      -> { @object.call(false) }.should raise_consistent_error(TypeError, "no implicit conversion of false into Float")
    end
  end
end
